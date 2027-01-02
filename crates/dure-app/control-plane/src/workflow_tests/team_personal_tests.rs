//! The personal workspace over this backend's local operations (#2651),
//! where its person and this backend's agents talk, and nobody else.

use dure_team::conversation::{Range, Visibility};
use dure_team::home::{HomeChange, Origin, TeamOrigin, Turn};
use dure_team::host::{Command, Query, Refusal};
use dure_team::id::{AgentRef, ClientId, DeliveryId, PrincipalId, ResourceId, TurnId};
use std::sync::Weak;

use super::native_session_lookup_tests::seed_native_owner;
use super::*;

const TEAM: &str = "team.v1";

/// Neither a running provider on its own nor this process's claim on its
/// own means that a reply can still arrive. Reading never settles the row.
pub(super) async fn check_prepared_wait(
    state: &ServiceState,
    binding: &dure_app::AgentInteractionBindingV1,
    id: &dure_app::AgentClientMessageIdV1,
    read: impl AsyncFn() -> Value,
) {
    let runtimes = &state.agent_conversation_runtimes;
    let commands = runtimes.resolve(binding).unwrap();
    let session = &binding.interaction_session_id;
    assert!(runtimes.retire(session, &binding.runtime).unwrap());
    let retired = read().await;
    runtimes.register(binding.clone(), commands).unwrap();
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path()),
    )
    .await
    .unwrap();
    let original: String = sqlx::query_scalar(
        "SELECT provider_receipt_json FROM agent_turn_effects
        WHERE interaction_session_id = ?1 AND client_message_id = ?2 AND state = 'prepared'",
    )
    .bind(session.as_str())
    .bind(id.as_str())
    .fetch_one(&pool)
    .await
    .unwrap();
    let change = async |receipt: &str| {
        let changed = sqlx::query(
            "UPDATE agent_turn_effects SET provider_receipt_json = ?3
            WHERE interaction_session_id = ?1 AND client_message_id = ?2 AND state = 'prepared'",
        )
        .bind(session.as_str())
        .bind(id.as_str())
        .bind(receipt)
        .execute(&pool)
        .await
        .unwrap();
        assert_eq!(changed.rows_affected(), 1);
    };
    change(r#"{"owner":"earlier"}"#).await;
    let abandoned = read().await;
    change(&original).await;
    let running = read().await;
    assert_eq!(
        [retired, abandoned, running],
        [
            json!("delivery.unconfirmed"),
            json!("delivery.unconfirmed"),
            json!("delivery.waiting")
        ]
    );
}

/// One request over the backend wire, as a client sends it.
pub(super) async fn request(
    state: &ServiceState,
    operation: &str,
    body: Value,
) -> Result<Value, BackendDispatchError> {
    let mut wire = orchestration_backend_request(state, operation, "", Value::Null);
    wire.operation = operation.into();
    wire.expected.required_capabilities = vec![TEAM.into()];
    wire.body = body;
    dispatch(state, &wire).await
}

pub(super) fn refused(result: Result<Value, BackendDispatchError>) -> String {
    backend_error_body(result.unwrap_err())["code"]
        .as_str()
        .unwrap()
        .to_owned()
}

async fn status(state: &ServiceState) -> Value {
    let body = json!({ "schemaVersion": 1 });
    request(state, "team.status", body).await.unwrap()
}

/// A command, as the person's, or as the agent `agent`'s process says it
/// runs as.
pub(super) async fn command(
    state: &ServiceState,
    agent: Option<&str>,
    command: &Command,
) -> Result<Value, BackendDispatchError> {
    let mut body = json!({ "schemaVersion": 1, "command": command });
    if let Some(agent) = agent {
        body["agent"] = json!({ "agentId": agent });
    }
    request(state, "team.personal_command", body).await
}

pub(super) async fn query(
    state: &ServiceState,
    agent: Option<&str>,
    query: &Query,
) -> Result<Value, BackendDispatchError> {
    let mut body = json!({ "schemaVersion": 1, "query": query });
    if let Some(agent) = agent {
        body["agent"] = json!({ "agentId": agent });
    }
    request(state, "team.personal_query", body).await
}

/// The backend, hosting, with its person's workspace on.
pub(super) async fn turned_on() -> (TempDir, ServiceState) {
    let (root, state, _, _) = fixture(Vec::new()).await;
    state.phone_hub.seed_personal_choice(true);
    state.phone_hub.host(Weak::new()).await.unwrap();
    assert_eq!(status(&state).await["personal"]["on"], true);
    (root, state)
}

pub(super) fn client(id: &str) -> ClientId {
    ClientId::new(id).unwrap()
}

/// Makes `notes`, open, as the person.
pub(super) async fn notes(state: &ServiceState) -> ResourceId {
    let create = Command::CreateChannel {
        name: "notes".to_string(),
        visibility: Visibility::Open,
        client_id: client("c-notes"),
    };
    let made = command(state, None, &create).await.unwrap();
    serde_json::from_value(made["reply"]["id"].clone()).unwrap()
}

pub(super) fn register(agent: &str) -> Command {
    Command::RegisterAgent {
        agent: AgentRef::new(agent).unwrap(),
        managers: Vec::new(),
    }
}

/// Registers an agent of this backend and seats it in `conversation`, as
/// the person: its principal there.
pub(super) async fn add(
    state: &ServiceState,
    agent: &str,
    conversation: &ResourceId,
) -> PrincipalId {
    let registered = command(state, None, &register(agent)).await.unwrap();
    let principal: PrincipalId =
        serde_json::from_value(registered["reply"]["principal"].clone()).unwrap();
    let seat = Command::SeatAgent {
        conversation: conversation.clone(),
        agent: principal.clone(),
        with_managers: false,
    };
    let seated = command(state, None, &seat).await.unwrap();
    assert_eq!(seated["reply"], json!({ "reply": "done" }));
    principal
}

pub(super) fn post(conversation: &ResourceId, body: &str, id: &str) -> Command {
    Command::Post {
        conversation: conversation.clone(),
        thread: None,
        body: body.to_string(),
        mentions: Vec::new(),
        attachments: Vec::new(),
        client_id: client(id),
        ask: None,
        answers: None,
        replaces: None,
        signed: None,
    }
}

pub(super) fn latest(conversation: &ResourceId) -> Query {
    Query::Timeline {
        conversation: conversation.clone(),
        range: Range::Latest,
        limit: 10,
    }
}

fn feature_missing(feature: &str) -> Value {
    json!({ "refused": "feature_missing", "why": { "feature": feature } })
}

#[tokio::test]
async fn retired_personal_operations_are_unsupported() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    state.phone_hub.host(Weak::new()).await.unwrap();
    for (operation, body) in [
        ("team.personal_agents", json!({ "schemaVersion": 1 })),
        (
            "team.personal_switch",
            json!({ "schemaVersion": 1, "on": false }),
        ),
    ] {
        let answer = request(&state, operation, body).await;
        assert_eq!(
            refused(answer),
            "backend_operation_unsupported",
            "{operation}"
        );
    }
}

/// A workspace nobody switched is off, and asking founds nothing. One that
/// an older app switched keeps its choice, also for the next backend.
#[tokio::test]
async fn status_preserves_the_stored_choice_without_blocking_messages() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let unhosted = request(&state, "team.status", json!({ "schemaVersion": 1 })).await;
    assert_eq!(refused(unhosted), "team_not_hosted");
    // A request nobody can read is told apart, also by a backend that doesn't host.
    let unread = request(&state, "team.personal_query", json!({ "schemaVersion": 2 })).await;
    assert_eq!(refused(unread), "team_request_invalid");
    state.phone_hub.host(Weak::new()).await.unwrap();
    let off = status(&state).await;
    assert_eq!(off["personal"]["on"], false, "{off}");
    assert_eq!(off["personal"].get("organizationId"), None, "{off}");
    assert_eq!(off["unsaved"], false);
    // It says what it offers, on or off: its agents, the list, kept
    // notices, and no join.
    let features = off["personal"]["features"].as_array().unwrap();
    for offered in ["agents.v1", "conversations.recent.v1", "kept_notices.v1"] {
        assert!(features.contains(&json!(offered)), "{off}");
    }
    assert!(!features.contains(&json!("join.v1")), "{off}");
    // Nothing of it is written while nothing is kept.
    let place = state.home.join("team").join("personal");
    assert!(!place.exists(), "{}", place.display());

    state.phone_hub.shutdown().await;
    state.phone_hub.seed_personal_choice(true);
    state.phone_hub.host(Weak::new()).await.unwrap();
    let on = status(&state).await;
    let organization = on["personal"]["organizationId"].clone();
    assert!(organization.is_string(), "{on}");
    assert!(on["personal"]["person"].is_string(), "{on}");
    let conversation = notes(&state).await;

    state.phone_hub.shutdown().await;
    state.phone_hub.host(Weak::new()).await.unwrap();
    let kept = status(&state).await;
    assert_eq!(kept["personal"], on["personal"], "the same workspace, on");

    state.phone_hub.shutdown().await;
    state.phone_hub.seed_personal_choice(false);
    state.phone_hub.host(Weak::new()).await.unwrap();
    let off = status(&state).await;
    assert_eq!(off["personal"]["on"], false, "{off}");
    assert_eq!(off["personal"]["organizationId"], organization, "{off}");
    state.phone_hub.shutdown().await;
    state.phone_hub.host(Weak::new()).await.unwrap();
    assert_eq!(status(&state).await, off, "the same workspace, off");
    let posted = command(&state, None, &post(&conversation, "hi", "c-1"))
        .await
        .unwrap();
    assert_eq!(posted["reply"]["reply"], "posted", "{posted}");
    let read = Query::Conversations {
        after: None,
        limit: 10,
    };
    let listed = query(&state, None, &read).await.unwrap();
    let items = &listed["answer"]["with"]["items"];
    assert_eq!(
        items[0]["conversation"]["id"],
        json!(conversation),
        "{listed}"
    );
}

#[tokio::test]
async fn an_agents_channel_post_offers_no_choices() {
    let (_root, state) = turned_on().await;
    let agent = "agent-lead";
    known_agent(&state, agent, "project-one").await;
    let channel = notes(&state).await;
    add(&state, agent, &channel).await;
    let sent = post(&channel, "Which?\n- One\n- Two", "c-which");
    command(&state, Some(agent), &sent).await.unwrap();
    let page = super::kept_notice_tests::timeline(&state, &json!(channel)).await;
    assert_eq!(page.len(), 1);
    assert_eq!(page[0].get("choices"), None);
}

#[tokio::test]
async fn only_the_newest_direct_question_offers_choices_on_the_page_and_watch() {
    use super::team_personal_files_tests::direct_with;
    use crate::phone_hub::personal_ops::opened;

    let (_root, state) = turned_on().await;
    let agent = "agent-lead";
    known_agent(&state, agent, "project-one").await;
    let dm = direct_with(&state, agent).await;
    let text = "Which?\n1. **Here**\n2. There";
    let cursor = watch(&state, None).await;
    for id in ["c-first", "c-second"] {
        let mut sent = json!(post(&dm, text, id));
        sent["choices"] = json!(["Injected"]);
        let parsed: Command = serde_json::from_value(sent.clone()).unwrap();
        assert_eq!(json!(parsed).get("choices"), None);
        let body = json!({"schemaVersion": 1, "agent": {"agentId": agent}, "command": sent});
        let posted = request(&state, "team.personal_command", body)
            .await
            .unwrap();
        assert_eq!(posted["reply"]["reply"], "posted", "{posted}");
    }
    let page = async || super::kept_notice_tests::timeline(&state, &json!(dm)).await;
    let feed = watch(&state, Some(&cursor["cursor"])).await;
    let events: Vec<_> = feed["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| event["event"] == "posted")
        .cloned()
        .collect();
    for messages in [page().await, events] {
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].get("choices"), None);
        assert_eq!(messages[1]["body"], text);
        assert_eq!(messages[1]["choices"], json!(["Here", "There"]));
    }
    let search = Query::Search {
        text: "There".into(),
        kinds: Vec::new(),
        conversation: None,
        before: None,
        limit: 10,
    };
    let found = query(&state, None, &search).await.unwrap();
    let hits = found["answer"]["with"]["hits"].as_array().unwrap();
    assert_eq!(hits.len(), 2);
    assert!(hits.iter().all(|hit| hit.get("choices").is_none()));

    let (workspace, home) = opened(&state, None).await.unwrap();
    let person = crate::team::Who::Person {
        present: Default::default(),
    };
    let crate::team::Decided::Done(stored) =
        workspace.ask(&home, person, latest(&dm)).await.unwrap()
    else {
        panic!("timeline refused")
    };
    let kept = &json!(stored)["with"]["messages"][1];
    assert_eq!(kept["body"], text);
    assert_eq!(kept.get("choices"), None);
    command(&state, None, &post(&dm, text, "c-person"))
        .await
        .unwrap();
    let messages = page().await;
    assert_eq!(messages.len(), 3);
    assert!(messages.iter().all(|m| m.get("choices").is_none()));

    let mut card = post(&dm, text, "c-card");
    if let Command::Post { ask, .. } = &mut card {
        *ask = Some(Box::default());
    }
    command(&state, Some(agent), &card).await.unwrap();
    let messages = page().await;
    assert!(messages[3]["ask"].is_object());
    assert_eq!(messages[3].get("choices"), None);
}

/// The person makes a channel and adds an agent this backend runs. The
/// agent posts as itself, the person reads it, and nothing is signed.
#[tokio::test]
async fn an_agent_of_this_backend_posts_and_its_person_reads_it() {
    let (_root, state) = turned_on().await;
    known_agent(&state, "agent-lead", "project-one").await;
    let conversation = notes(&state).await;
    let lead = add(&state, "agent-lead", &conversation).await;
    // Registered again, it is the same principal.
    let again = command(&state, None, &register("agent-lead"))
        .await
        .unwrap();
    assert_eq!(again["reply"]["principal"], json!(lead));

    let posted = command(
        &state,
        Some("agent-lead"),
        &post(&conversation, "the tests pass", "c-lead-1"),
    )
    .await
    .unwrap();
    assert_eq!(posted["reply"]["reply"], "posted", "{posted}");
    let thanked = command(&state, None, &post(&conversation, "thanks", "c-mina-1"))
        .await
        .unwrap();
    assert_eq!(thanked["reply"]["reply"], "posted", "{thanked}");

    let person = status(&state).await["personal"]["person"].clone();
    let read = query(&state, None, &latest(&conversation)).await.unwrap();
    let messages = read["answer"]["with"]["messages"]
        .as_array()
        .unwrap()
        .clone();
    let authors: Vec<&Value> = messages.iter().map(|message| &message["author"]).collect();
    assert_eq!(authors, [&json!(lead), &person]);
    let unsigned = |message: &Value| message.get("signed").is_none_or(Value::is_null);
    assert!(messages.iter().all(unsigned), "{read}");
    // The agent reads its channel too, as itself.
    let read = query(&state, Some("agent-lead"), &latest(&conversation)).await;
    assert_eq!(read.unwrap()["answer"]["with"]["messages"], json!(messages));
}

/// What an agent works for comes from this backend's own record of its
/// turn, as the home of its agents. With no record it posts. Once its home
/// says its turn is for a delivery the host never gave it, it is refused:
/// no turn started with that delivery, so nothing is done in a sender's
/// name. With the home's records unread, the second post would go through.
#[tokio::test]
async fn an_agent_works_for_what_its_home_records_its_turn_is_for() {
    let (_root, state) = turned_on().await;
    known_agent(&state, "agent-lead", "project-one").await;
    let conversation = notes(&state).await;
    add(&state, "agent-lead", &conversation).await;
    let first = post(&conversation, "the tests pass", "c-lead-1");
    let posted = command(&state, Some("agent-lead"), &first).await.unwrap();
    assert_eq!(posted["reply"]["reply"], "posted", "{posted}");

    let opened = crate::phone_hub::personal_ops::opened_at_home(&state).await;
    let origin = TeamOrigin {
        organization: opened.organization.clone(),
        requester: opened.person.clone(),
        through: Vec::new(),
        by_owner: true,
        conversation: conversation.clone(),
        thread: 1,
        delivery: DeliveryId::new("dlv-never").unwrap(),
    };
    let turn = Turn::Running {
        origin: Origin::Team(origin),
        turn: TurnId::new("turn-1").unwrap(),
    };
    let agent = AgentRef::new("agent-lead").unwrap();
    opened
        .keep_at_home(vec![HomeChange::SetTurn { agent, turn }])
        .await
        .unwrap();
    let second = post(&conversation, "and the build", "c-lead-2");
    let refused = command(&state, Some("agent-lead"), &second).await.unwrap();
    let unknown = serde_json::to_value(Refusal::UnknownDelivery).unwrap();
    assert_eq!(refused["refused"], unknown, "{refused}");
}

/// Only an agent this backend runs comes in, and only once its person adds
/// it. One of another backend, or none at all, is refused: as the agent a
/// request names, and as the agent its person registers.
#[tokio::test]
async fn only_an_agent_this_backend_runs_comes_into_the_workspace() {
    let (_root, state) = turned_on().await;
    known_agent(&state, "agent-lead", "project-one").await;
    let conversation = notes(&state).await;

    let elsewhere = command(&state, None, &register("agent-elsewhere")).await;
    assert_eq!(
        elsewhere.unwrap(),
        json!({ "schemaVersion": 1, "refusedAtHome": "unknown_agent" })
    );
    let invalid = command(&state, None, &register("Agent:With:Colons")).await;
    assert_eq!(invalid.unwrap()["refusedAtHome"], "unknown_agent");

    let hello = post(&conversation, "hello", "c-1");
    assert_eq!(
        refused(command(&state, Some("agent-elsewhere"), &hello).await),
        "team_agent_unknown"
    );
    assert_eq!(
        refused(query(&state, Some("agent-elsewhere"), &latest(&conversation)).await),
        "team_agent_unknown"
    );
    // Of this backend, and not added yet.
    let unadded = command(&state, Some("agent-lead"), &hello).await.unwrap();
    assert_eq!(unadded["refusedAtHome"], "not_registered");

    add(&state, "agent-lead", &conversation).await;
    let posted = command(&state, Some("agent-lead"), &hello).await.unwrap();
    assert_eq!(posted["reply"]["reply"], "posted", "{posted}");
}

/// A terminal speaks as the agent bound to its Session. One no agent ever
/// ran in, the person's own shell, speaks and reads as the person, as a
/// request that names nobody does. Refused, never taken as the person's: a
/// Session its agent left for another (a process left there still names
/// it), one two agents are bound to, and an agent this backend doesn't run
/// whatever Session comes with it.
#[tokio::test]
async fn a_terminal_speaks_as_its_agent_and_the_persons_own_shell_as_the_person() {
    let (_root, state) = turned_on().await;
    seed_native_owner(&state, "agent-lead", "lead-session", "lead-workspace").await;
    let conversation = notes(&state).await;
    let lead = add(&state, "agent-lead", &conversation).await;
    let session = |session: &str| json!({ "sessionId": session, "workspaceId": "lead-workspace" });
    let from = |claim: Value, id: &str| {
        json!({
            "schemaVersion": 1,
            "command": post(&conversation, "hello", id),
            "agent": claim,
        })
    };
    let post_from = |claim: Value, id: &'static str| {
        let body = from(claim, id);
        let state = &state;
        async move { request(state, "team.personal_command", body).await }
    };
    for (claim, id) in [
        (session("lead-session"), "c-lead"),
        (session("shell-session"), "c-shell"),
    ] {
        let posted = post_from(json!({ "session": claim }), id).await.unwrap();
        assert_eq!(posted["reply"]["reply"], "posted", "{posted}");
    }
    let person = status(&state).await["personal"]["person"].clone();
    let read = request(
        &state,
        "team.personal_query",
        json!({
            "schemaVersion": 1,
            "query": latest(&conversation),
            "agent": { "session": session("shell-session") },
        }),
    )
    .await
    .unwrap();
    let authors: Vec<Value> = read["answer"]["with"]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|message| message["author"].clone())
        .collect();
    assert_eq!(authors, [json!(lead), person]);
    let elsewhere = json!({ "agentId": "agent-elsewhere", "session": session("shell-session") });
    assert_eq!(
        refused(post_from(elsewhere, "c-elsewhere").await),
        "team_agent_unknown"
    );

    // The lead moves to another Session: the one it left names nobody now.
    let agent_id = AgentIdV1::new("agent-lead").unwrap();
    let mut authority = state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    authority.binding.session_id = "lead-session-2".into();
    authority.binding.binding_generation += 1;
    authority.binding.bound_at_ms += 1;
    authority.terminal_epoch = "terminal-lead-session-2".into();
    authority.updated_at_ms += 1;
    state
        .store
        .upsert_agent_checkpoint_binding_authority(&authority)
        .await
        .unwrap();
    let left = json!({ "session": session("lead-session") });
    assert_eq!(
        refused(post_from(left, "c-left").await),
        "team_agent_unknown"
    );
    let moved = post_from(json!({ "session": session("lead-session-2") }), "c-moved");
    assert_eq!(moved.await.unwrap()["reply"]["reply"], "posted");

    seed_native_owner(&state, "agent-other", "lead-session-2", "lead-workspace").await;
    let both = json!({ "session": session("lead-session-2") });
    assert_eq!(
        refused(post_from(both, "c-both").await),
        "team_agent_unknown"
    );
}

/// What only a backend says on its own, who manages an agent and what
/// became of a delivery, comes from no request: neither its person's nor an
/// agent's.
#[tokio::test]
async fn what_only_a_backend_says_is_taken_from_no_request() {
    let (_root, state) = turned_on().await;
    known_agent(&state, "agent-lead", "project-one").await;
    let conversation = notes(&state).await;
    let lead = add(&state, "agent-lead", &conversation).await;
    let managers = Command::SetManagers {
        agent: lead.clone(),
        managers: vec![lead],
    };
    let settle: Command = serde_json::from_value(json!({
        "do": "settle",
        "delivery": "dlv-1",
        "settlement": "taken",
    }))
    .unwrap();
    for backend_only in [managers, settle] {
        for agent in [None, Some("agent-lead")] {
            let refused = command(&state, agent, &backend_only).await.unwrap();
            assert_eq!(refused["refusedAtHome"], "backend_only", "{agent:?}");
        }
    }
}

/// Nobody else comes in: no invite, no join, no membership log, and nobody
/// put in a channel who is not its person. What would let a second person
/// in is not offered there.
#[tokio::test]
async fn nobody_else_comes_into_the_personal_workspace() {
    let (_root, state) = turned_on().await;
    let conversation = notes(&state).await;
    let theo = PrincipalId::new("prn-theo").unwrap();

    let members = Query::Members {
        after: 0,
        superseded_after: 0,
        limit: 10,
    };
    let pending = Query::PendingJoins {
        after: None,
        limit: 10,
    };
    for (asked, feature) in [(members, "members.v1"), (pending, "join.v1")] {
        let answer = query(&state, None, &asked).await.unwrap();
        assert_eq!(answer["refused"], feature_missing(feature));
    }
    let refuse = Command::RefuseJoin {
        principal: theo.clone(),
    };
    let answer = command(&state, None, &refuse).await.unwrap();
    assert_eq!(answer["refused"], feature_missing("join.v1"));
    // Putting anybody else in a channel finds nobody to put there.
    let add_member = Command::AddMember {
        conversation,
        person: theo,
    };
    let answer = command(&state, None, &add_member).await.unwrap();
    assert_eq!(answer["refused"], json!({ "refused": "unknown_principal" }));
}

/// The team link's operations reach none of it: the hosted list never shows
/// it, and freezing or deleting it by its id finds nothing hosted.
#[tokio::test]
async fn the_hosted_organizations_operations_never_reach_the_personal_workspace() {
    let (_root, state) = turned_on().await;
    let organization = status(&state).await["personal"]["organizationId"].clone();
    let list = json!({ "schemaVersion": 1 });
    let listed = state.phone_hub.dispatch("phone_hub.team_list", &list).await;
    assert_eq!(listed.unwrap()["organizations"], json!([]));
    for operation in ["phone_hub.team_freeze", "phone_hub.team_delete"] {
        let body = json!({ "schemaVersion": 1, "organizationId": organization });
        let refused = state
            .phone_hub
            .dispatch(operation, &body)
            .await
            .unwrap_err();
        assert_eq!(refused.code, "team_organization_unknown", "{operation}");
    }
    assert_eq!(
        status(&state).await["personal"]["organizationId"],
        organization
    );
}

pub(super) async fn watch(state: &ServiceState, cursor: Option<&Value>) -> Value {
    let mut body = json!({ "schemaVersion": 1, "limit": 50 });
    if let Some(cursor) = cursor {
        body["cursor"] = cursor.clone();
    }
    let watched = request(state, "team.personal_watch", body).await.unwrap();
    assert_eq!(watched["answer"]["answer"], "watched", "{watched}");
    watched["answer"]["with"].clone()
}

/// A window's watch starts with a gap, hears of what is logged as soon as it
/// is, and with nothing to tell answers so after a few seconds with a cursor
/// to go on from.
#[tokio::test]
async fn a_window_hears_at_once_of_what_is_logged() {
    let (_root, state) = turned_on().await;
    let conversation = notes(&state).await;
    let first = watch(&state, None).await;
    assert_eq!(first["gap"], true, "{first}");

    let quiet = watch(&state, Some(&first["cursor"])).await;
    assert_eq!(quiet["gap"], false, "{quiet}");
    assert_eq!(quiet["events"], json!([]), "{quiet}");

    let watching = watch(&state, Some(&quiet["cursor"]));
    let posting = async {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        command(&state, None, &post(&conversation, "hello", "c-hello"))
            .await
            .unwrap()
    };
    // Well before the watch's own wait is over: what was logged woke it.
    let (heard, posted) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        tokio::join!(watching, posting)
    })
    .await
    .expect("the post wakes the watch");
    assert_eq!(posted["reply"]["reply"], "posted", "{posted}");
    let events = heard["events"].as_array().unwrap();
    assert!(
        events
            .iter()
            .any(|event| event["event"] == "posted" && event["body"] == "hello"),
        "{heard}"
    );
}

#[tokio::test]
async fn a_personal_watch_refuses_an_agent_claim() {
    let (_root, state) = turned_on().await;
    known_agent(&state, "agent-lead", "project-one").await;
    let conversation = notes(&state).await;
    add(&state, "agent-lead", &conversation).await;
    let body = json!({ "schemaVersion": 1, "limit": 1, "agent": { "agentId": "agent-lead" } });
    let answer = request(&state, "team.personal_watch", body).await;
    assert_eq!(refused(answer), "team_request_invalid");
}

#[tokio::test]
async fn verifiable_quotes_resolve_across_agents_and_enrich_names_without_founding_on_miss() {
    use crate::phone_hub::test_support::personal_phones;
    use dure_phone_hub::permission::{Asks, PhonePermission};
    use dure_phone_hub::personal::PersonalBackend as _;
    use tokio::io::AsyncWriteExt as _;

    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let state = Arc::new(state);
    state.phone_hub.host(Arc::downgrade(&state)).await.unwrap();
    known_agent(&state, "agent-lead", "project-one").await;
    known_agent(&state, "agent-worker", "project-one").await;

    // Sends one raw JSON backend request over a real local socket (`handle_connection`).
    async fn over_socket_raw(
        state: &Arc<ServiceState>,
        capabilities: &[&str],
        body: Value,
    ) -> Value {
        let (mut client_stream, server_stream) = crate::fixture_stream::pair().await;
        let served = tokio::spawn(crate::handle_connection(
            Arc::clone(state),
            server_stream.into(),
        ));
        let envelope = json!({
            "schemaVersion": 1,
            "apiVersion": BACKEND_PROTOCOL_API,
            "kind": BACKEND_REQUEST_KIND,
            "requestId": "req-quote-origin",
            "operation": "team.personal_command",
            "expected": {
                "backendId": state.descriptor.backend_id,
                "generation": state.descriptor.generation,
                "protocol": {
                    "minimum": { "major": 1, "minor": 0 },
                    "maximum": { "major": 1, "minor": 0 },
                },
                "requiredCapabilities": capabilities,
            },
            "body": body,
        });
        let line = format!("{envelope}\n");
        client_stream.write_all(line.as_bytes()).await.unwrap();
        let mut response = Vec::new();
        crate::first_line(&mut client_stream, &mut response, 65_536)
            .await
            .unwrap();
        drop(client_stream);
        let _ = served.await;
        serde_json::from_slice(&response).unwrap()
    }

    async fn over_socket(state: &Arc<ServiceState>, capabilities: &[&str], body: Value) -> Value {
        let parsed = over_socket_raw(state, capabilities, body).await;
        assert_eq!(parsed["kind"], BACKEND_RESPONSE_KIND, "{parsed}");
        parsed["result"].clone()
    }

    // Resolving an unknown quote before any personal workspace exists refuses
    // without founding the workspace on disk.
    let missing_id = dure_team::id::QuoteId::new("quo-00000000000000000000000000000001").unwrap();
    let miss = query(
        &state,
        Some("agent-worker"),
        &Query::Quote {
            id: missing_id.clone(),
        },
    )
    .await
    .unwrap();
    assert_eq!(miss["refused"], json!({ "refused": "unknown_quote" }));
    assert!(status(&state).await["personal"]["organizationId"].is_null());

    // Foreign / unknown agent claims are refused even before workspace founding.
    let unknown_agent = query(
        &state,
        Some("agent-missing"),
        &Query::Quote { id: missing_id },
    )
    .await;
    assert_eq!(refused(unknown_agent), "team_agent_unknown");

    // Open lead's DM with the person and post a --permission question as lead.
    let opened = request(
        &state,
        "team.personal_open",
        json!({ "schemaVersion": 1, "agentId": "agent-lead" }),
    )
    .await
    .unwrap();
    let dm: ResourceId = serde_json::from_value(opened["conversation"].clone()).unwrap();
    let permission_question = || dure_team::ask::Question {
        response: Some(dure_team::ask::AskResponse::Select {
            options: vec![
                dure_team::ask::AskOption {
                    id: "1".into(),
                    label: "Approve".into(),
                    description_markdown: None,
                },
                dure_team::ask::AskOption {
                    id: "2".into(),
                    label: "Deny".into(),
                    description_markdown: None,
                },
            ],
            min_selections: 1,
            max_selections: 1,
        }),
        permission: true,
        ..dure_team::ask::Question::default()
    };

    // 1. Signed desktop app over local socket: answer to a permission question
    //    is marked `app` and can be quoted & resolved by an unregistered local agent.
    let asked = command(
        &state,
        Some("agent-lead"),
        &Command::Post {
            conversation: dm.clone(),
            thread: None,
            body: "Deploy v2 to staging?".into(),
            mentions: Vec::new(),
            attachments: Vec::new(),
            client_id: client("c-q1"),
            ask: Some(Box::new(permission_question())),
            answers: None,
            replaces: None,
            signed: None,
        },
    )
    .await
    .unwrap();
    let q_seq = asked["reply"]["seq"].as_u64().unwrap();

    state.storage_inspection.set_test_allow_desktop_caller(true);
    state
        .storage_inspection
        .set_test_signed_desktop_caller(true);
    let answered = over_socket(
        &state,
        &[TEAM],
        json!({
            "schemaVersion": 1,
            "command": Command::Post {
                conversation: dm.clone(),
                thread: None,
                body: String::new(),
                mentions: Vec::new(),
                attachments: Vec::new(),
                client_id: client("c-a1"),
                ask: None,
                answers: Some(Box::new(dure_team::ask::Answers {
                    seq: q_seq,
                    value: Some(dure_team::ask::AskAnswer::Select {
                        option_ids: vec!["1".into()],
                    }),
                })),
                replaces: None,
                signed: None,
            }
        }),
    )
    .await;
    assert_eq!(answered["reply"]["reply"], "posted", "{answered}");

    let quoted = command(
        &state,
        Some("agent-lead"),
        &Command::Quote {
            conversation: dm.clone(),
            seq: q_seq,
        },
    )
    .await
    .unwrap();
    let quote_id: dure_team::id::QuoteId =
        serde_json::from_value(quoted["reply"]["id"].clone()).unwrap();

    // `agent-worker` was never registered in the personal workspace and cannot
    // read lead's DM, yet it resolves the single quote with enriched agent names.
    let blocked_dm = query(&state, Some("agent-worker"), &latest(&dm))
        .await
        .unwrap();
    assert_eq!(blocked_dm["refusedAtHome"], json!("not_registered"));

    let resolved = query(&state, Some("agent-worker"), &Query::Quote { id: quote_id })
        .await
        .unwrap();
    let quote = &resolved["answer"]["with"];
    assert_eq!(quote["body"], "Approve");
    assert_eq!(quote["author"]["kind"], "person");
    assert_eq!(quote["author"]["origin"], "app");
    assert_eq!(quote["place"]["withAgent"], "agent-lead");
    assert!(quote["place"]["withAgentName"].as_str().is_some());
    assert_eq!(quote["question"]["permission"], true);
    assert_eq!(quote["question"]["body"], "Deploy v2 to staging?");
    assert_eq!(quote["question"]["askedByAgent"], "agent-lead");
    assert!(quote["question"]["askedByAgentName"].as_str().is_some());

    // 2. Paired phone (`PersonalPhones`) message is marked `phone` and can be quoted.
    let phones = Arc::new(personal_phones(&state).await);
    let phone_post = json!({
        "schemaVersion": 1,
        "command": post(&dm, "Approved from my phone.", "c-phone-1"),
    });
    let phones_for_post = Arc::clone(&phones);
    let phone_posted = tokio::task::spawn_blocking(move || {
        let permission = PhonePermission::always();
        phones_for_post
            .request(
                "team.personal_command",
                phone_post,
                Duration::from_secs(10),
                Asks::Writes(&permission),
            )
            .unwrap()
    })
    .await
    .unwrap();
    let phone_seq = phone_posted["reply"]["seq"].as_u64().unwrap();
    let phone_quoted = command(
        &state,
        Some("agent-lead"),
        &Command::Quote {
            conversation: dm.clone(),
            seq: phone_seq,
        },
    )
    .await
    .unwrap();
    let phone_quote_id: dure_team::id::QuoteId =
        serde_json::from_value(phone_quoted["reply"]["id"].clone()).unwrap();
    let phone_resolved = query(
        &state,
        Some("agent-worker"),
        &Query::Quote {
            id: phone_quote_id.clone(),
        },
    )
    .await
    .unwrap();
    assert_eq!(
        phone_resolved["answer"]["with"]["body"],
        "Approved from my phone."
    );
    assert_eq!(
        phone_resolved["answer"]["with"]["author"]["origin"],
        "phone"
    );

    // 3. Messages sent any other way still post cleanly as the person,
    //    but CANNOT be quoted (`unverified_origin`), even if the request body
    //    tries to claim an origin.
    // (a) Unverified local socket (CLI / script / agent calling without agent claim):
    //     top-level unknown fields like `personOrigin` are rejected outright, and
    //     smuggling `personOrigin` inside `command` still posts unverified.
    state
        .storage_inspection
        .set_test_allow_desktop_caller(false);
    state
        .storage_inspection
        .set_test_signed_desktop_caller(false);
    let smuggled_top = over_socket_raw(
        &state,
        &[TEAM],
        json!({
            "schemaVersion": 1,
            "personOrigin": "app",
            "command": post(&dm, "Smuggled top-level origin", "c-cli-top"),
        }),
    )
    .await;
    assert_eq!(smuggled_top["kind"], BACKEND_ERROR_KIND, "{smuggled_top}");
    assert_eq!(smuggled_top["error"]["code"], "team_request_invalid");

    let mut smuggled_cmd =
        serde_json::to_value(post(&dm, "Forged by local CLI", "c-cli-1")).unwrap();
    smuggled_cmd["personOrigin"] = json!("app");
    let cli_post = over_socket(
        &state,
        &[TEAM],
        json!({
            "schemaVersion": 1,
            "command": smuggled_cmd,
        }),
    )
    .await;
    let cli_seq = cli_post["reply"]["seq"].as_u64().unwrap();
    let cli_quote = command(
        &state,
        Some("agent-lead"),
        &Command::Quote {
            conversation: dm.clone(),
            seq: cli_seq,
        },
    )
    .await
    .unwrap();
    assert_eq!(
        cli_quote["refused"],
        json!({ "refused": "invalid_quote", "why": "unverified_origin" })
    );

    // (b) Unsigned desktop / Linux (`allow = true`, `signed = false`).
    state.storage_inspection.set_test_allow_desktop_caller(true);
    state
        .storage_inspection
        .set_test_signed_desktop_caller(false);
    let unsigned_post = over_socket(
        &state,
        &[TEAM],
        json!({
            "schemaVersion": 1,
            "command": post(&dm, "Unsigned build message", "c-unsigned-1"),
        }),
    )
    .await;
    let unsigned_seq = unsigned_post["reply"]["seq"].as_u64().unwrap();
    let unsigned_quote = command(
        &state,
        Some("agent-lead"),
        &Command::Quote {
            conversation: dm.clone(),
            seq: unsigned_seq,
        },
    )
    .await
    .unwrap();
    assert_eq!(
        unsigned_quote["refused"],
        json!({ "refused": "invalid_quote", "why": "unverified_origin" })
    );

    // (c) Over SSH gateway (`backend.transport.ssh_gateway`) even if signed flag is true.
    state
        .storage_inspection
        .set_test_signed_desktop_caller(true);
    let ssh_post = over_socket(
        &state,
        &[TEAM, "backend.transport.ssh_gateway"],
        json!({
            "schemaVersion": 1,
            "command": post(&dm, "Sent over SSH gateway", "c-ssh-1"),
        }),
    )
    .await;
    let ssh_seq = ssh_post["reply"]["seq"].as_u64().unwrap();
    let ssh_quote = command(
        &state,
        Some("agent-lead"),
        &Command::Quote {
            conversation: dm.clone(),
            seq: ssh_seq,
        },
    )
    .await
    .unwrap();
    assert_eq!(
        ssh_quote["refused"],
        json!({ "refused": "invalid_quote", "why": "unverified_origin" })
    );

    // (d) Direct `personal_ops::dispatch` (no verified connection).
    let direct_post = command(&state, None, &post(&dm, "Direct dispatch", "c-direct-1"))
        .await
        .unwrap();
    let direct_seq = direct_post["reply"]["seq"].as_u64().unwrap();
    let direct_quote = command(
        &state,
        Some("agent-lead"),
        &Command::Quote {
            conversation: dm.clone(),
            seq: direct_seq,
        },
    )
    .await
    .unwrap();
    assert_eq!(
        direct_quote["refused"],
        json!({ "refused": "invalid_quote", "why": "unverified_origin" })
    );

    // (e) A teammate's forwarded question (`question-org-...`, #5686) posted
    //     from the signed desktop app carries the teammate's words, not the
    //     owner's, so it posts unmarked and is refused as a quote.
    state.storage_inspection.set_test_allow_desktop_caller(true);
    state
        .storage_inspection
        .set_test_signed_desktop_caller(true);
    let forwarded_post = over_socket(
        &state,
        &[TEAM],
        json!({
            "schemaVersion": 1,
            "command": post(
                &dm,
                "Teammate question forwarded via Work",
                "question-org-trial-1-0",
            ),
        }),
    )
    .await;
    let forwarded_seq = forwarded_post["reply"]["seq"].as_u64().unwrap();
    let forwarded_quote = command(
        &state,
        Some("agent-lead"),
        &Command::Quote {
            conversation: dm.clone(),
            seq: forwarded_seq,
        },
    )
    .await
    .unwrap();
    assert_eq!(
        forwarded_quote["refused"],
        json!({ "refused": "invalid_quote", "why": "unverified_origin" })
    );

    // 4. An unverified edit to an already-quoted phone message clears its
    //    verified origin so tampered text can never resolve as a quote.
    state
        .storage_inspection
        .set_test_allow_desktop_caller(false);
    state
        .storage_inspection
        .set_test_signed_desktop_caller(false);
    let tampered = over_socket(
        &state,
        &[TEAM],
        json!({
            "schemaVersion": 1,
            "command": Command::Edit {
                conversation: dm.clone(),
                seq: phone_seq,
                body: "Tampered text".into(),
                signed: None,
            }
        }),
    )
    .await;
    assert_eq!(tampered["reply"], json!({ "reply": "done" }), "{tampered}");
    let after_tamper = query(
        &state,
        Some("agent-worker"),
        &Query::Quote { id: phone_quote_id },
    )
    .await
    .unwrap();
    assert_eq!(
        after_tamper["refused"],
        json!({ "refused": "invalid_quote", "why": "unverified_origin" })
    );
}
