//! The phone lists a cloud agent that somebody stopped while nobody knows how
//! its last turn ended, and reads its conversation (#4607).
use super::*;
use crate::phone_hub::test_support::{Phone, chat_feed, phone_registry};
use crate::workflow_tests::child_result_delivery_tests::{ChatConversation, chat_coordinator};
use crate::workflow_tests::convergence::HANG_DEADLINE;
use crate::workflow_tests::phone_hub_chat_tests::{hosted, remove, send_to};
use dure_app::AgentTimelineLifecycleStateV1 as State;
use dure_hub_protocol::agent_chat::{
    AgentChatActionState, AgentChatAnswer, AgentChatItem, AgentChatRefusal,
    HubAgentChatActionResult, HubAgentChatTimelineResult, HubChatSession,
};
use dure_hub_protocol::catalog::{SessionApproval, SessionPresentation, UnreachableBox};
use dure_hub_protocol::hello::HubRequest;
use dure_phone_hub::host::THIS_BOX_ID;
use dure_phone_hub::layout::{SessionPlacement, SidebarLayout};

/// The cloud agent on a backend whose hub a phone is paired with.
async fn paired() -> (Cloud, Phone) {
    let chat = Cloud::new().await;
    let state = Arc::into_inner(chat.state).expect("only the test holds the backend");
    // The fixture hosts it for nobody.
    state.phone_hub.shutdown().await;
    let (state, phone) = hosted(state).await;
    (Cloud { state, ..chat }, phone)
}

impl Cloud {
    fn id(&self) -> &str {
        self.binding.agent_id.as_str()
    }

    async fn stop(&self) {
        crate::agent_runtime_close_apply::apply(
            &self.state,
            "cloud-stop",
            crate::agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
                schema_version: 1,
                agent_id: self.binding.agent_id.clone(),
            },
        )
        .await
        .unwrap();
    }

    /// Its last turn is settled after all.
    async fn settle(&self) {
        let binding = self.page().await.binding;
        let written = self
            .state
            .store
            .agent_provider_cursor(&binding.interaction_session_id, &binding.runtime)
            .await
            .unwrap();
        let mut conversation = ChatConversation {
            sequence: written.committed_through_sequence,
            binding,
        };
        let completed = conversation.lifecycle("settled", State::TurnCompleted);
        conversation.commit(&self.state, vec![completed]).await;
    }

    async fn sql(&self, sql: &'static str) {
        let options = sqlx::sqlite::SqliteConnectOptions::new()
            .filename(self.state.store.database_path())
            .foreign_keys(false);
        let pool = sqlx::SqlitePool::connect_with(options).await.unwrap();
        sqlx::query(sql).execute(&pool).await.unwrap();
        pool.close().await;
    }
}

async fn listed(phone: &Phone) -> Vec<String> {
    let rows = phone.catalog().await.chat_sessions.into_iter();
    rows.map(|row| row.agent_id).collect()
}

async fn until_listed(phone: &Phone, agents: &[&str]) {
    // The relay turns away a phone that asks without a pause.
    let reads = async {
        while listed(phone).await != agents {
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    };
    tokio::time::timeout(HANG_DEADLINE, reads)
        .await
        .unwrap_or_else(|_| panic!("the phone never listed {agents:?}"));
}

/// The one row the phone lists.
async fn row(phone: &Phone) -> HubChatSession {
    let mut rows = phone.catalog().await.chat_sessions;
    assert_eq!(rows.len(), 1, "{rows:?}");
    rows.remove(0)
}

async fn timeline(phone: &Phone, agent_id: &str) -> HubAgentChatTimelineResult {
    phone
        .ask(HubRequest::AgentChatTimelineV1 {
            box_id: THIS_BOX_ID.into(),
            agent_id: agent_id.into(),
            before: None,
            limit: None,
        })
        .await
}

/// What the row says of an agent that ended with its turn unconfirmed.
fn says_ended(row: &HubChatSession) {
    let shown = row.presentation.as_ref().expect("what it shows");
    assert_eq!(shown.display_state.as_deref(), Some("exited"));
    assert_eq!(shown.cloud_turn_unconfirmed, Some(true));
    assert_eq!(shown.resting_since_ms, None);
    assert_eq!(shown.approval, None);
    assert_eq!(shown.working_since_ms, None);
    assert!(shown.activity_at.is_some(), "a time for its row");
    assert!(shown.removable);
}

/// The sidebar of an app that has not heard yet that `agent_id` ended.
fn sidebar_with(agent_id: &str) -> SidebarLayout {
    let presentation = SessionPresentation {
        agent_id: Some(agent_id.into()),
        display_state: Some("approval".into()),
        working_since_ms: Some(1),
        approval: Some(SessionApproval::default()),
        project_name: Some("dure".into()),
        ..SessionPresentation::default()
    };
    let seat = SessionPlacement {
        desktop: "Workspace".into(),
        project: "dure".into(),
        title: "Cloud worker".into(),
        order: 0,
        branch: None,
        presentation: Some(presentation),
    };
    SidebarLayout {
        placements: [(agent_id.to_string(), seat)].into(),
        desktop_order: vec!["Workspace".into()],
        ..SidebarLayout::default()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stopped_cloud_agent_is_listed_as_ended_until_its_turn_is_settled() {
    for app in ["never attached", "attached", "closed"] {
        let (chat, phone) = paired().await;
        let _feed = chat_feed(&chat.state);
        if app != "never attached" {
            let kept = chat.state.phone_hub.kept_layout().await.unwrap();
            kept.publish(sidebar_with(chat.id()));
            if app == "closed" {
                kept.screen_left();
            }
        }
        chat.lose().await;
        chat.stop().await;
        until_listed(&phone, &[chat.id()]).await;

        let shown = row(&phone).await;
        says_ended(&shown);
        if app != "never attached" {
            assert_eq!(shown.display_title.as_deref(), Some("Cloud worker"));
            let project = shown.presentation.unwrap().project_name;
            assert_eq!(project.as_deref(), Some("dure"), "{app}");
        }

        chat.settle().await;
        until_listed(&phone, &[]).await;
        chat.state.phone_hub.shutdown().await;
    }
}

/// Reading a stopped agent's conversation wakes nothing, and nothing a phone
/// sends it is taken, as for every other stopped agent.
#[tokio::test(flavor = "multi_thread")]
async fn a_stopped_cloud_agents_conversation_is_for_reading_only() {
    let (chat, phone) = paired().await;
    let feed = chat_feed(&chat.state);
    chat.lose().await;
    chat.stop().await;
    until_listed(&phone, &[chat.id()]).await;
    let (before, attempts) = (chat.page().await, chat.read("attempts"));

    let read = timeline(&phone, chat.id())
        .await
        .timeline
        .expect("a timeline");
    assert!(
        read.items
            .iter()
            .any(|item| matches!(item, AgentChatItem::Message { text, .. } if text == "First")),
        "{read:?}"
    );
    assert_eq!(read.turn, None);
    assert_eq!(read.pending, []);

    // The person let this phone answer for them.
    let registry = phone_registry(&chat.state.phone_hub).await;
    let device_id = phone.field("deviceId");
    assert!(registry.decide_answers(device_id, true).unwrap());
    let (box_id, agent_id) = (THIS_BOX_ID.to_string(), chat.id().to_string());
    let answer: HubAgentChatActionResult = phone
        .ask(HubRequest::AgentChatAnswerV1 {
            expected_interaction_session_id: None,
            box_id: box_id.clone(),
            agent_id: agent_id.clone(),
            action_id: "press-2".into(),
            request_id: "request-1".into(),
            answer: AgentChatAnswer::Permission {
                allow: false,
                shown: None,
            },
        })
        .await;
    let interrupt: HubAgentChatActionResult = phone
        .ask(HubRequest::AgentChatInterruptV1 {
            box_id,
            agent_id,
            action_id: "press-3".into(),
            turn_id: "turn-1".into(),
        })
        .await;
    let sent = send_to(&phone, chat.id(), "press-1", "Are you there?").await;
    for refused in [sent, answer, interrupt] {
        assert_eq!(refused.state, AgentChatActionState::Refused, "{refused:?}");
        assert_eq!(
            refused.code,
            Some(AgentChatRefusal::AgentNotFound),
            "{refused:?}"
        );
    }
    assert_eq!(chat.page().await, before, "nothing was written");
    assert_eq!(chat.read("attempts"), attempts, "nothing was started");

    // The conversation it opened stays readable while no feed runs, until
    // its turn is settled.
    drop(feed);
    assert!(timeline(&phone, chat.id()).await.timeline.is_some());
    chat.settle().await;
    let gone = timeline(&phone, chat.id()).await;
    assert_eq!(gone.code, Some(AgentChatRefusal::AgentNotFound));
    chat.state.phone_hub.shutdown().await;
}

/// The other stopped agents stay off the list: a local Chat agent, and a
/// cloud agent whose turn completed, or was canceled by its stop.
#[tokio::test(flavor = "multi_thread")]
async fn other_stopped_agents_stay_off_the_list() {
    let (chat, phone) = paired().await;
    let (mut local, _provider) = chat_coordinator(&chat.state).await;
    let started = local.lifecycle("started-1", State::TurnStarted);
    local.commit(&chat.state, vec![started]).await;
    local.stop(&chat.state).await;
    chat.lose().await;
    chat.stop().await;
    let _feed = chat_feed(&chat.state);
    // One snapshot told the feed of both.
    until_listed(&phone, &[chat.id()]).await;
    let refused = timeline(&phone, local.binding.agent_id.as_str()).await;
    assert_eq!(refused.code, Some(AgentChatRefusal::AgentNotFound));
    chat.state.phone_hub.shutdown().await;

    for turn in ["completed", "canceled by the stop"] {
        let (chat, phone) = paired().await;
        let _feed = chat_feed(&chat.state);
        until_listed(&phone, &[chat.id()]).await;
        if turn == "completed" {
            chat.flag("finish");
            chat.lose().await;
        }
        chat.stop().await;
        chat.idle().await;
        until_listed(&phone, &[]).await;
        let refused = timeline(&phone, chat.id()).await;
        assert_eq!(
            refused.code,
            Some(AgentChatRefusal::AgentNotFound),
            "{turn}"
        );
        chat.state.phone_hub.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stopped_cloud_agent_a_schedule_started_stays_off_the_list() {
    let (chat, phone) = paired().await;
    let _feed = chat_feed(&chat.state);
    chat.lose().await;
    chat.stop().await;
    until_listed(&phone, &[chat.id()]).await;
    chat.sql(
        "INSERT INTO schedule_occurrences (idempotency_key, schedule_id, schema_version, schedule_revision, run_template_json, state, operation_id, created_at_ms, updated_at_ms) \
         SELECT 'scheduled-key', 'schedule-1', 2, 1, '{}', 'started', operation_id, 1, 1 FROM agent_spawn_receipts",
    )
    .await;
    assert_eq!(listed(&phone).await, Vec::<String>::new());
    let refused = timeline(&phone, chat.id()).await;
    assert_eq!(refused.code, Some(AgentChatRefusal::AgentNotFound));
    chat.state.phone_hub.shutdown().await;
}

/// The phone's own Remove takes the row away, though its turn stays unknown.
#[tokio::test(flavor = "multi_thread")]
async fn a_phone_removes_a_stopped_cloud_agent() {
    let (chat, phone) = paired().await;
    let _feed = chat_feed(&chat.state);
    chat.lose().await;
    chat.stop().await;
    until_listed(&phone, &[chat.id()]).await;
    let removed = remove(&phone, chat.id(), "press-1").await;
    assert!(removed.removed, "{removed:?}");
    assert_eq!(listed(&phone).await, Vec::<String>::new());
    let refused = timeline(&phone, chat.id()).await;
    assert_eq!(refused.code, Some(AgentChatRefusal::AgentNotFound));
    chat.state.phone_hub.shutdown().await;
}

/// What can't be read of a stopped agent costs the list no other agent, and
/// the phone is told that the list may be short.
#[tokio::test(flavor = "multi_thread")]
async fn a_stopped_agent_that_cannot_be_read_leaves_the_others_listed() {
    let (chat, phone) = paired().await;
    let (local, _provider) = chat_coordinator(&chat.state).await;
    let _feed = chat_feed(&chat.state);
    chat.lose().await;
    chat.stop().await;
    let local = local.binding.agent_id.as_str();
    until_listed(&phone, &[local, chat.id()]).await;
    chat.sql("ALTER TABLE schedule_occurrences RENAME TO schedule_occurrences_away")
        .await;
    let catalog = phone.catalog().await;
    assert_eq!(catalog.chat_sessions.len(), 1);
    assert_eq!(catalog.chat_sessions[0].agent_id, local);
    let told = |of: &UnreachableBox| of.detail == "This computer could not read its chat agents";
    assert!(
        catalog.unreachable.iter().any(told),
        "{:?}",
        catalog.unreachable
    );
    chat.state.phone_hub.shutdown().await;
}
