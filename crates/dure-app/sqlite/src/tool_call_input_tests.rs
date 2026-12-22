use super::*;
use crate::tool_call_input::{ROWS_SEARCHED, RUNNING_ROW};
use dure_app::AgentTimelineToolStateV1 as State;

/// Row `id`: a state of call "call-1", run with `command`.
fn call(id: &str, state: State, command: Option<&str>) -> AgentTimelineMutationV1 {
    let output = (state != State::Running).then(|| json!("output"));
    AgentTimelineMutationV1::Append {
        item: AgentTimelineItemDraftV1 {
            item_id: AgentTimelineItemIdV1::new(id).unwrap(),
            turn_id: None,
            client_message_id: None,
            provider_message_id: None,
            body: AgentTimelineItemBodyV1::Tool {
                tool_call_id: "call-1".into(),
                name: "Bash".into(),
                state,
                input: command.map(|command| json!({ "command": command })),
                output,
            },
            created_at_ms: 100,
        },
    }
}

fn running(command: &str) -> AgentTimelineMutationV1 {
    call("running", State::Running, Some(command))
}

/// Applies each of `events` as its own provider event, numbered from `first`.
async fn apply(store: &SqliteDomainStore, first: i64, events: Vec<AgentTimelineMutationV1>) {
    for (sequence, event) in (first..).zip(events) {
        store
            .apply_agent_provider_event(&provider_event(sequence, vec![event]))
            .await
            .unwrap();
    }
}

/// The command each row of the call has, oldest first.
async fn commands(store: &SqliteDomainStore) -> Vec<Option<String>> {
    sqlx::query_scalar(
        "SELECT json_extract(body_json, '$.input.command') FROM agent_timeline_rows \
         WHERE body_type = 'tool' ORDER BY sequence",
    )
    .fetch_all(&store.pool)
    .await
    .unwrap()
}

fn some(command: &str) -> Option<String> {
    Some(command.into())
}

#[tokio::test]
async fn an_ended_call_keeps_its_input_once_and_a_replay_of_its_start_is_the_same_item() {
    for state in [State::Completed, State::Failed, State::Canceled] {
        let root = TempDir::new().unwrap();
        let store = provision(&root.path().join("ended.sqlite")).await;
        let ended = call("ended", state, Some("ls"));
        apply(&store, 1, vec![running("ls"), ended.clone()]).await;
        assert_eq!(commands(&store).await, [None, some("ls")]);

        // The same rows again, as a provider that lost the acknowledgment
        // sends them under new sequences.
        apply(&store, 3, vec![running("ls"), ended]).await;
        assert_eq!(commands(&store).await, [None, some("ls")]);

        // Another start under the same ID is still refused.
        let other = call("ended", State::Running, Some("ls"));
        assert!(
            store
                .apply_agent_provider_event(&provider_event(5, vec![other]))
                .await
                .is_err()
        );
    }
}

#[tokio::test]
async fn a_call_that_has_not_ended_keeps_its_input() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("running.sqlite")).await;
    // Its turn is cut off, as by a crash or a cancel.
    apply(
        &store,
        1,
        vec![
            running("ls"),
            session_lifecycle("cut", AgentTimelineLifecycleStateV1::TurnCanceled, 100),
        ],
    )
    .await;
    assert_eq!(commands(&store).await, [some("ls")]);

    // A changed start is a different item while it still has its input.
    assert!(
        store
            .apply_agent_provider_event(&provider_event(3, vec![running("pwd")]))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn both_rows_keep_their_input_unless_they_have_the_same_one_in_the_same_turn() {
    let turn = |id| session_lifecycle(id, AgentTimelineLifecycleStateV1::TurnCompleted, 100);
    for (between, command) in [
        (Vec::new(), Some("ls -a")),
        // A provider that does not repeat the input, or one that did not fit.
        (Vec::new(), None),
        (vec![turn("turn-end")], Some("ls")),
    ] {
        let root = TempDir::new().unwrap();
        let store = provision(&root.path().join("both.sqlite")).await;
        let mut events = vec![running("ls")];
        events.extend(between);
        events.push(call("ended", State::Completed, command));
        apply(&store, 1, events).await;
        assert_eq!(
            commands(&store).await,
            [some("ls"), command.map(str::to_owned)]
        );
    }
}

#[tokio::test]
async fn a_start_is_looked_for_in_the_rows_just_before_its_end_by_index() {
    for (between, kept) in [(ROWS_SEARCHED - 1, None), (ROWS_SEARCHED, some("ls"))] {
        let root = TempDir::new().unwrap();
        let store = provision(&root.path().join("near.sqlite")).await;
        let mut events = vec![running("ls")];
        events.extend((0..between).map(|index| {
            session_lifecycle(
                &format!("between-{index}"),
                AgentTimelineLifecycleStateV1::SessionReady,
                100,
            )
        }));
        events.push(call("ended", State::Completed, Some("ls")));
        apply(&store, 1, events).await;
        assert_eq!(commands(&store).await, [kept, some("ls")]);

        let plan: Vec<(i64, i64, i64, String)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "EXPLAIN QUERY PLAN {RUNNING_ROW}"
        )))
        .bind("interaction-1")
        .bind("timeline-epoch-1")
        .bind(ROWS_SEARCHED)
        .bind("call-1")
        .bind(ROWS_SEARCHED)
        .fetch_all(&store.pool)
        .await
        .unwrap();
        assert!(
            !plan
                .iter()
                .any(|step| step.3.contains("SCAN agent_timeline_rows")
                    || step.3.contains("TEMP B-TREE")),
            "{plan:#?}"
        );
    }
}
