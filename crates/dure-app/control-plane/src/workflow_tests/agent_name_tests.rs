use tokio::time::Duration;

use super::*;
use crate::agent_change_feed::AgentChangeEvent;

/// One request over the backend wire, as a client sends it.
async fn request(
    state: &ServiceState,
    operation: &str,
    body: Value,
) -> Result<Value, BackendDispatchError> {
    let mut wire = orchestration_backend_request(state, operation, "", Value::Null);
    wire.operation = operation.into();
    wire.expected.required_capabilities = vec!["agent_name.v1".into()];
    wire.body = body;
    dispatch(state, &wire).await
}

/// A rename of `agent` to `name`, asked by `caller` (None for a person).
pub(super) async fn rename(
    state: &ServiceState,
    agent: &str,
    name: &str,
    caller: Option<Value>,
) -> Result<Value, BackendDispatchError> {
    let mut body = json!({ "schemaVersion": 1, "agentId": agent, "name": name });
    if let Some(caller) = caller {
        body["caller"] = caller;
    }
    request(state, "agent_name.set", body).await
}

/// A Chat agent's tool shell, as its environment claims it.
fn agent_caller(agent: &str) -> Option<Value> {
    Some(json!({ "agentId": agent }))
}

fn refused(result: Result<Value, BackendDispatchError>) -> String {
    backend_error_body(result.unwrap_err())["code"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// The name somebody gave the Agent, if anybody did.
async fn given(state: &ServiceState, agent: &str) -> Option<String> {
    let agent_id = AgentIdV1::new(agent).unwrap();
    let names = state.store.given_agent_names(&[agent_id]).await.unwrap();
    names.into_iter().next().and_then(|(_, name)| name)
}

/// What a person names an Agent (#1978) its backend keeps. Its display name,
/// which other computers send to, stays the one it is registered by.
#[tokio::test]
async fn a_person_names_an_agent_in_plain_words() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    known_agent(&state, "agent-a", "project-one").await;
    for changed in [true, false] {
        assert_eq!(
            rename(&state, "agent-a", "  서버 메시지 ", None)
                .await
                .unwrap(),
            json!({ "schemaVersion": 1, "name": "서버 메시지", "changed": changed })
        );
    }
    assert_eq!(
        given(&state, "agent-a").await.as_deref(),
        Some("서버 메시지")
    );
    let agent_id = AgentIdV1::new("agent-a").unwrap();
    let record = state.store.agent(&agent_id).await.unwrap().unwrap();
    assert_eq!(record.display_name, "agent-a");
}

/// An agent renames itself and other Agents, whoever manages them, but
/// never a name a person gave.
#[tokio::test]
async fn an_agent_renames_agents_but_never_a_name_a_person_gave() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    for agent in ["agent-lead", "agent-worker", "agent-other"] {
        known_agent(&state, agent, "project-one").await;
    }
    let lead = || agent_caller("agent-lead");
    for (agent, name) in [
        ("agent-lead", "Release lead"),
        ("agent-other", "Phone messages"),
    ] {
        rename(&state, agent, name, lead()).await.unwrap();
        assert_eq!(given(&state, agent).await.as_deref(), Some(name));
    }
    rename(&state, "agent-worker", "Phone message tests", None)
        .await
        .unwrap();
    for caller in [lead(), agent_caller("agent-worker")] {
        assert_eq!(
            refused(rename(&state, "agent-worker", "Something else", caller).await),
            "agent_name_named_by_person"
        );
    }
    assert_eq!(
        given(&state, "agent-worker").await.as_deref(),
        Some("Phone message tests")
    );
}

/// A Dure terminal pane names its Session, which no Agent is bound to: a
/// person types there, so the Agent can't rename itself afterwards.
#[tokio::test]
async fn a_session_no_agent_is_bound_to_renames_as_a_person() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    known_agent(&state, "agent-a", "project-one").await;
    let pane =
        json!({ "session": { "sessionId": "session-shell", "workspaceId": "workspace-shell" } });
    rename(&state, "agent-a", "Phone messages", Some(pane))
        .await
        .unwrap();
    assert_eq!(
        refused(rename(&state, "agent-a", "Mine", agent_caller("agent-a")).await),
        "agent_name_named_by_person"
    );
}

/// An agent on another computer can't be looked up here, so its client
/// says who asks. Nothing said is a person.
#[tokio::test]
async fn a_client_says_an_agent_of_another_computer_asks() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    for agent in ["agent-a", "agent-b"] {
        known_agent(&state, agent, "project-one").await;
    }
    let by_agent = |agent: &str, name: &str| json!({ "schemaVersion": 1, "agentId": agent, "name": name, "by": "agent" });
    request(
        &state,
        "agent_name.set",
        by_agent("agent-a", "Phone messages"),
    )
    .await
    .unwrap();
    rename(&state, "agent-a", "Release notes", agent_caller("agent-b"))
        .await
        .unwrap();
    assert_eq!(
        given(&state, "agent-a").await.as_deref(),
        Some("Release notes"),
        "an agent's name, which another agent may change"
    );

    rename(&state, "agent-b", "Docs", None).await.unwrap();
    assert_eq!(
        refused(request(&state, "agent_name.set", by_agent("agent-b", "Mine")).await),
        "agent_name_named_by_person"
    );
    let body = json!({ "schemaVersion": 1, "agentId": "agent-b", "name": "Mine", "by": "robot" });
    assert_eq!(
        refused(request(&state, "agent_name.set", body).await),
        "agent_manager_request_invalid"
    );
}

#[tokio::test]
async fn a_name_is_kept_as_one_line_and_a_rename_without_words_is_refused() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    known_agent(&state, "agent-a", "project-one").await;
    let longest = "가".repeat(dure_app::MAX_AGENT_NAME_CHARS);
    let kept = rename(&state, "agent-a", &format!("{longest}가"), None)
        .await
        .unwrap();
    assert_eq!(kept["name"], json!(longest), "a longer name is cut");
    let kept = rename(&state, "agent-a", "two\nlines", None).await.unwrap();
    assert_eq!(kept["name"], json!("two lines"));
    for name in ["", "  ", "\n"] {
        assert_eq!(
            refused(rename(&state, "agent-a", name, None).await),
            "agent_manager_request_invalid",
            "{name:?}"
        );
    }
    assert_eq!(
        refused(rename(&state, "agent-unknown", "Phone messages", None).await),
        "agent_name_agent_not_found"
    );
    for body in [
        json!({ "schemaVersion": 2, "agentId": "agent-a", "name": "Phone messages" }),
        json!({ "schemaVersion": 1, "agentId": "agent-a" }),
        json!({ "schemaVersion": 1, "agentId": "agent-a", "name": "Phone messages", "caller": {} }),
        json!({ "schemaVersion": 1, "agentId": "agent-a", "name": "Phone messages", "color": "red" }),
    ] {
        assert_eq!(
            refused(request(&state, "agent_name.set", body.clone()).await),
            "agent_manager_request_invalid",
            "{body}"
        );
    }
    assert_eq!(given(&state, "agent-a").await.as_deref(), Some("two lines"));
}

/// What clients read each Agent is called, beside its manager.
async fn called(state: &ServiceState, agents: &[&str]) -> Value {
    let body = json!({ "schemaVersion": 1, "agentIds": agents });
    request(state, "agent_manager.links", body).await.unwrap()["names"].clone()
}

/// Every client reads a name where it reads who manages the Agent, and its
/// feed names the Agent once per change.
#[tokio::test]
async fn clients_read_a_name_and_hear_of_a_rename() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    for agent in ["agent-a", "agent-b"] {
        known_agent(&state, agent, "project-one").await;
    }
    let mut changes = state
        .agent_manager_changes
        .feed_with_coalesce(Duration::ZERO);
    let agents = ["agent-a", "agent-b", "agent-unknown"];
    assert_eq!(
        called(&state, &agents).await,
        json!({ "agent-a": null, "agent-b": null }),
        "an Agent this backend doesn't know has no answer"
    );
    let heard = || AgentChangeEvent::Changed(vec![AgentIdV1::new("agent-a").unwrap()]);

    rename(&state, "agent-a", "서버 메시지", None)
        .await
        .unwrap();
    assert_eq!(changes.next().await.unwrap(), heard());
    assert_eq!(
        called(&state, &agents).await,
        json!({ "agent-a": "서버 메시지", "agent-b": null })
    );
    rename(&state, "agent-a", "서버 메시지", None)
        .await
        .unwrap();
    assert_eq!(changes.queued(), None, "nothing changed");

    let take_back = json!({ "schemaVersion": 1, "agentId": "agent-a", "name": null });
    assert_eq!(
        request(&state, "agent_name.set", take_back).await.unwrap(),
        json!({ "schemaVersion": 1, "name": null, "changed": true })
    );
    assert_eq!(changes.next().await.unwrap(), heard());
    assert_eq!(
        called(&state, &["agent-a"]).await,
        json!({ "agent-a": null })
    );
}

/// A name an app kept from before backends held any gives way to one a person
/// gave here, and the app hears which stands.
#[tokio::test]
async fn an_initial_name_answers_with_the_one_that_stands() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    known_agent(&state, "agent-a", "project-one").await;
    let initial = |name: &str| json!({ "schemaVersion": 1, "agentId": "agent-a", "name": name, "initial": true });
    for (name, changed) in [("Kept in the app", true), ("Kept elsewhere", false)] {
        assert_eq!(
            request(&state, "agent_name.set", initial(name))
                .await
                .unwrap(),
            json!({ "schemaVersion": 1, "name": "Kept in the app", "changed": changed })
        );
    }
}

/// An Agent whose Run was given a name is called by it until somebody names
/// the Agent, and again once that name is taken back.
#[tokio::test]
async fn an_agent_is_called_by_the_name_its_run_was_given() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let repository = crate::workspace_git::tests::repository().await;
    let folder = dunce::canonicalize(repository.path()).unwrap();
    register_project(
        &state.projects_catalog_path,
        "named-project".into(),
        "Named fixture".into(),
        folder.to_str().unwrap().into(),
    )
    .unwrap();
    let authority = BackendRequestAuthority {
        backend_id: state.descriptor.backend_id.clone(),
        generation: state.descriptor.generation.clone(),
    };
    for (key, supplied, run_name) in [
        ("run-named", true, json!("lead-auth")),
        ("run-unnamed", false, Value::Null),
    ] {
        let mut start = json!({
            "schemaVersion": 1,
            "idempotencyKey": key,
            "projectId": "named-project",
            "providerId": "codex",
            "agentName": "lead-auth",
            "interactionPreference": "native_cli",
            "worktree": { "kind": "project_root" },
            "promptDigest": null,
        });
        if supplied {
            start["agentNameSupplied"] = json!(true);
        } else {
            start["agentName"] = json!(crate::agent_spawn_api::agent_name::made_up_agent_name(
                "codex", key
            ));
        }
        let preview = preview_agent_spawn(&state, &authority, &start)
            .await
            .unwrap();
        let id = preview["receipt"]["plan"]["agentId"].as_str().unwrap();
        known_agent(&state, id, "project-one").await;
        assert_eq!(called(&state, &[id]).await[id], run_name);
        rename(&state, id, "Phone messages", None).await.unwrap();
        assert_eq!(called(&state, &[id]).await[id], "Phone messages");
        let take_back = json!({ "schemaVersion": 1, "agentId": id, "name": null });
        let taken = request(&state, "agent_name.set", take_back).await.unwrap();
        assert_eq!(taken["name"], run_name);
        assert_eq!(called(&state, &[id]).await[id], run_name);
    }
}

/// A Run a schedule began is titled by that schedule beside the names, which
/// stay what somebody gave: the schedule names no Agent. Only the schedule's
/// version that began this very Run titles it, and only while it is kept.
#[tokio::test]
async fn clients_read_the_schedule_that_began_a_run_beside_the_names() {
    for deleted in [false, true] {
        a_schedule_titles_its_run_until_it_changes(deleted).await;
    }
}

async fn a_schedule_titles_its_run_until_it_changes(deleted: bool) {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let repository = crate::workspace_git::tests::repository().await;
    let folder = dunce::canonicalize(repository.path()).unwrap();
    register_project(
        &state.projects_catalog_path,
        "scheduled-project".into(),
        "Scheduled fixture".into(),
        folder.to_str().unwrap().into(),
    )
    .unwrap();
    let authority = BackendRequestAuthority {
        backend_id: state.descriptor.backend_id.clone(),
        generation: state.descriptor.generation.clone(),
    };
    let start = json!({
        "schemaVersion": 1,
        "idempotencyKey": "occurrence-1",
        "projectId": "scheduled-project",
        "providerId": "codex",
        "agentName": crate::agent_spawn_api::agent_name::made_up_agent_name("scheduled", "occurrence-1"),
        "interactionPreference": "native_cli",
        "worktree": { "kind": "project_root" },
        "promptDigest": null,
    });
    let preview = preview_agent_spawn(&state, &authority, &start)
        .await
        .unwrap();
    let id = preview["receipt"]["plan"]["agentId"].as_str().unwrap();
    let run = preview["receipt"]["operationId"].as_str().unwrap();
    known_agent(&state, id, "project-one").await;
    let links = || async {
        let body = json!({ "schemaVersion": 1, "agentIds": [id] });
        request(&state, "agent_manager.links", body).await.unwrap()
    };
    assert!(links().await.get("scheduleNames").is_none());

    let mut put: SchedulePutRequestV1 = serde_json::from_value(json!({
        "schemaVersion": 1, "scheduleId": "morning-triage", "expectedRevision": 0,
        "idempotencyKey": "schedule-create", "name": "Morning triage", "enabled": true,
        "expression": "* * * * *", "timezone": "UTC",
        "runTemplate": { "projectId": "project-1", "providerId": "codex", "prompt": "Triage" },
    }))
    .unwrap();
    let store = &state.store;
    let schedule = store.put_schedule(&put, 60_000).await.unwrap();
    let untitled = json!({
        "schemaVersion": 1, "links": [], "names": { id: null }, "unread": [],
    });
    let mut titled = untitled.clone();
    titled["scheduleNames"] = json!({ id: "Morning triage" });
    // The schedule began another Run first: that titles this one nothing.
    for (occurrence, operation, answer) in [
        ("occurrence-0", "another-operation", &untitled),
        ("occurrence-1", run, &titled),
    ] {
        store
            .run_schedule_once(&schedule.schedule_id, 1, occurrence, 120_000)
            .await
            .unwrap();
        store
            .finish_schedule_launch(occurrence, Some(operation), None, 120_001)
            .await
            .unwrap();
        assert_eq!(&links().await, answer, "{occurrence}");
    }

    if deleted {
        let delete = dure_app::ScheduleDeleteRequestV1 {
            schema_version: SCHEDULE_SCHEMA_VERSION_V1,
            schedule_id: schedule.schedule_id,
            expected_revision: 1,
            idempotency_key: "schedule-delete".into(),
        };
        store.delete_schedule(&delete, 120_002).await.unwrap();
    } else {
        put.expected_revision = 1;
        put.idempotency_key = "schedule-edit".into();
        put.name = "Evening triage".into();
        store.put_schedule(&put, 120_002).await.unwrap();
    }
    assert_eq!(links().await, untitled, "deleted: {deleted}");
}
