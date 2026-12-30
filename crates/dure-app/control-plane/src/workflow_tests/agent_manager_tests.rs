use tokio::time::Duration;

use dure_backend_client::test_support::{local_profile, remote_profile, replace_catalog_profiles};

use super::client_link_tests::{
    GPU, HOST, HOST_KEY, OTHER_KEY, pin_keys, pinned, profiles_on_two_hosts, record_removals,
};
use super::*;
use crate::agent_change_feed::AgentChangeEvent;

/// One request over the backend wire, as a client sends it.
async fn manager_request(
    state: &ServiceState,
    operation: &str,
    body: Value,
) -> Result<Value, BackendDispatchError> {
    let mut wire = orchestration_backend_request(state, operation, "", Value::Null);
    wire.operation = operation.into();
    wire.expected.required_capabilities = vec!["agent_manager.v1".into()];
    wire.body = body;
    dispatch(state, &wire).await
}

pub(super) async fn choose(
    state: &ServiceState,
    agent_ids: &[&str],
    choice: Value,
) -> Result<Value, BackendDispatchError> {
    manager_request(
        state,
        "agent_manager.choose",
        json!({ "schemaVersion": 1, "agentIds": agent_ids, "managerChoice": choice }),
    )
    .await
}

fn refused(result: Result<Value, BackendDispatchError>) -> String {
    backend_error_body(result.unwrap_err())["code"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// Issue #1288: a person's choice is recorded by the backend for every Agent
/// of one move, read back with each Agent's Run parent, and announced to the
/// clients that show it. Choosing again changes nothing and announces
/// nothing.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_choice_is_recorded_read_back_and_announced() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    for agent in ["agent-lead", "agent-a", "agent-b"] {
        known_agent(&state, agent, "project-one").await;
    }
    let mut changes = state
        .agent_manager_changes
        .feed_with_coalesce(Duration::ZERO);

    let moved = choose(
        &state,
        &["agent-a", "agent-b", "agent-a"],
        json!({ "agentId": "agent-lead" }),
    )
    .await
    .unwrap();
    assert_eq!(
        moved,
        json!({
            "schemaVersion": 1,
            "managerChoice": { "agentId": "agent-lead" },
            "agents": [
                { "agentId": "agent-a", "changed": true },
                { "agentId": "agent-b", "changed": true },
            ],
        })
    );
    assert_eq!(
        changes.next().await.unwrap(),
        AgentChangeEvent::Changed(vec![
            AgentIdV1::new("agent-a").unwrap(),
            AgentIdV1::new("agent-b").unwrap(),
        ])
    );

    let again = choose(&state, &["agent-a"], json!({ "agentId": "agent-lead" }))
        .await
        .unwrap();
    assert_eq!(
        again["agents"],
        json!([{ "agentId": "agent-a", "changed": false }])
    );
    let top = choose(&state, &["agent-b"], json!({ "topLevel": true }))
        .await
        .unwrap();
    assert_eq!(
        top["agents"],
        json!([{ "agentId": "agent-b", "changed": true }])
    );
    // The repeated choice announced nothing: the next event is the top level.
    assert_eq!(
        changes.next().await.unwrap(),
        AgentChangeEvent::Changed(vec![AgentIdV1::new("agent-b").unwrap()])
    );

    let links = manager_request(
        &state,
        "agent_manager.links",
        json!({ "schemaVersion": 1, "agentIds": ["agent-a", "agent-b", "agent-lead"] }),
    )
    .await
    .unwrap();
    assert_eq!(
        links,
        json!({
            "schemaVersion": 1,
            "links": [
                { "agentId": "agent-a", "managerChoice": { "agentId": "agent-lead" } },
                { "agentId": "agent-b", "managerChoice": { "topLevel": true } },
            ],
            // Known, and nobody named them.
            "names": { "agent-a": null, "agent-b": null, "agent-lead": null },
            "unread": [],
        })
    );
    assert_eq!(
        crate::agent_manager::manager_of(&state.store, &AgentIdV1::new("agent-a").unwrap())
            .await
            .unwrap(),
        Some(AgentIdV1::new("agent-lead").unwrap())
    );
    assert_eq!(
        crate::agent_manager::manager_of(&state.store, &AgentIdV1::new("agent-b").unwrap())
            .await
            .unwrap(),
        None
    );
}

/// A choice that can't hold is refused whole, by name: an Agent or manager
/// this backend doesn't know, the manager among the Agents moved, or one
/// below an Agent moved. A manager in another of this backend's projects is
/// a manager like a Run parent there. Nothing of a refused move is recorded.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_choice_that_cannot_hold_is_refused_whole() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    for agent in ["agent-lead", "agent-a", "agent-b"] {
        known_agent(&state, agent, "project-one").await;
    }
    known_agent(&state, "agent-elsewhere", "project-two").await;
    let under = |manager: &str| json!({ "agentId": manager });

    assert_eq!(
        refused(choose(&state, &["agent-a", "agent-unknown"], under("agent-lead")).await),
        "agent_manager_agent_not_found"
    );
    assert_eq!(
        refused(choose(&state, &["agent-unknown"], json!({ "topLevel": true })).await),
        "agent_manager_agent_not_found"
    );
    assert_eq!(
        refused(choose(&state, &["agent-a"], under("agent-unknown")).await),
        "agent_manager_manager_not_found"
    );
    assert_eq!(
        refused(choose(&state, &["agent-a", "agent-b"], under("agent-b")).await),
        "agent_manager_manager_is_moving"
    );
    choose(&state, &["agent-elsewhere"], under("agent-lead"))
        .await
        .unwrap();
    choose(&state, &["agent-b"], under("agent-a"))
        .await
        .unwrap();
    choose(&state, &["agent-lead"], under("agent-b"))
        .await
        .unwrap();
    assert_eq!(
        refused(choose(&state, &["agent-a"], under("agent-lead")).await),
        "agent_manager_manager_below"
    );
    for body in [
        json!({ "schemaVersion": 2, "agentIds": ["agent-a"], "managerChoice": { "topLevel": true } }),
        json!({ "schemaVersion": 1, "agentIds": [], "managerChoice": { "topLevel": true } }),
        json!({ "schemaVersion": 1, "agentIds": ["agent-a"], "managerChoice": { "topLevel": false } }),
    ] {
        assert_eq!(
            refused(manager_request(&state, "agent_manager.choose", body).await),
            "agent_manager_request_invalid"
        );
    }
    for count in [0, 129] {
        let agent_ids: Vec<String> = (0..count).map(|n| format!("agent-{n}")).collect();
        let body = json!({ "schemaVersion": 1, "agentIds": agent_ids });
        assert_eq!(
            refused(manager_request(&state, "agent_manager.links", body).await),
            "agent_manager_request_invalid"
        );
    }

    let links = manager_request(
        &state,
        "agent_manager.links",
        json!({
            "schemaVersion": 1,
            "agentIds": ["agent-a", "agent-b", "agent-lead", "agent-elsewhere"],
        }),
    )
    .await
    .unwrap();
    assert_eq!(
        links["links"],
        json!([
            { "agentId": "agent-b", "managerChoice": { "agentId": "agent-a" } },
            { "agentId": "agent-lead", "managerChoice": { "agentId": "agent-b" } },
            { "agentId": "agent-elsewhere", "managerChoice": { "agentId": "agent-lead" } },
        ])
    );
}

/// An Agent without a choice is managed by the parent its Run recorded, and
/// a choice overrides that parent without changing the Run. Following a Run
/// parent up also refuses a loop.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_choice_overrides_the_run_parent_without_changing_the_run() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let lead = known_agent(&state, "agent-lead", "project-one").await;
    known_agent(&state, "agent-other", "project-one").await;
    let repository = crate::workspace_git::tests::repository().await;
    register_project(
        &state.projects_catalog_path,
        "manager-project".into(),
        "Manager fixture".into(),
        dunce::canonicalize(repository.path())
            .unwrap()
            .to_str()
            .unwrap()
            .into(),
    )
    .unwrap();
    let authority = BackendRequestAuthority {
        backend_id: state.descriptor.backend_id.clone(),
        generation: state.descriptor.generation.clone(),
    };
    let preview = preview_agent_spawn(
        &state,
        &authority,
        &json!({
            "schemaVersion": 1,
            "idempotencyKey": "managed-worker",
            "projectId": "manager-project",
            "providerId": "codex",
            "agentName": "worker",
            "interactionPreference": "native_cli",
            "worktree": { "kind": "project_root" },
            "promptDigest": null,
            "parentAgent": { "agentId": "agent-lead" },
        }),
    )
    .await
    .unwrap();
    let worker_id = preview["receipt"]["plan"]["agentId"]
        .as_str()
        .unwrap()
        .to_owned();
    let worker = known_agent(&state, &worker_id, "project-one").await;
    let manager_of = |agent: AgentIdV1| {
        let store = Arc::clone(&state.store);
        async move {
            crate::agent_manager::manager_of(&store, &agent)
                .await
                .unwrap()
        }
    };
    assert_eq!(manager_of(worker.clone()).await, Some(lead.clone()));

    // The lead can't go under the worker its Run names as its child.
    assert_eq!(
        refused(choose(&state, &["agent-lead"], json!({ "agentId": worker_id })).await),
        "agent_manager_manager_below"
    );

    choose(
        &state,
        &[worker_id.as_str()],
        json!({ "agentId": "agent-other" }),
    )
    .await
    .unwrap();
    assert_eq!(
        manager_of(worker.clone()).await,
        Some(AgentIdV1::new("agent-other").unwrap())
    );
    let links = manager_request(
        &state,
        "agent_manager.links",
        json!({ "schemaVersion": 1, "agentIds": [worker_id] }),
    )
    .await
    .unwrap();
    assert_eq!(
        links["links"],
        json!([{
            "agentId": worker_id,
            "runParent": { "agentId": "agent-lead" },
            "managerChoice": { "agentId": "agent-other" },
        }])
    );
    // Now the lead may go under its former worker, and the worker can't go
    // back under its Run parent while the lead is under it.
    choose(&state, &["agent-lead"], json!({ "agentId": worker_id }))
        .await
        .unwrap();
    assert_eq!(
        refused(choose(&state, &[worker_id.as_str()], json!({ "runParent": true })).await),
        "agent_manager_manager_below"
    );

    // Put back, the worker follows its Run parent again. The choice stays
    // recorded as put back, so a client can tell it from one never made.
    choose(&state, &["agent-lead"], json!({ "topLevel": true }))
        .await
        .unwrap();
    let mut changes = state
        .agent_manager_changes
        .feed_with_coalesce(Duration::ZERO);
    let back = choose(&state, &[worker_id.as_str()], json!({ "runParent": true }))
        .await
        .unwrap();
    assert_eq!(
        back,
        json!({
            "schemaVersion": 1,
            "managerChoice": { "runParent": true },
            "agents": [{ "agentId": worker_id, "changed": true }],
        })
    );
    assert_eq!(
        changes.next().await.unwrap(),
        AgentChangeEvent::Changed(vec![worker.clone()])
    );
    assert_eq!(manager_of(worker.clone()).await, Some(lead.clone()));
    let links = manager_request(
        &state,
        "agent_manager.links",
        json!({ "schemaVersion": 1, "agentIds": [worker_id] }),
    )
    .await
    .unwrap();
    assert_eq!(
        links["links"][0]["managerChoice"],
        json!({ "runParent": true })
    );
}

/// Two crossing moves sent at once can't both pass the loop check: they are
/// checked one at a time, so the second sees the first and is refused.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn crossing_moves_sent_at_once_never_store_a_loop() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    for agent in ["agent-a", "agent-b"] {
        known_agent(&state, agent, "project-one").await;
    }
    let (a_under_b, b_under_a) = tokio::join!(
        choose(&state, &["agent-a"], json!({ "agentId": "agent-b" })),
        choose(&state, &["agent-b"], json!({ "agentId": "agent-a" })),
    );
    let outcomes = [a_under_b, b_under_a];
    assert_eq!(outcomes.iter().filter(|outcome| outcome.is_ok()).count(), 1);
    let refusal = outcomes.into_iter().find_map(Result::err).unwrap();
    assert_eq!(
        backend_error_body(refusal)["code"],
        json!("agent_manager_manager_below")
    );
}

/// The links this computer keeps of `agent_ids`, which run on the server
/// `profile` reaches.
pub(super) async fn server_links(state: &ServiceState, profile: &str, agent_ids: &[&str]) -> Value {
    let body = json!({ "schemaVersion": 1, "profileId": profile, "agentIds": agent_ids });
    let read = manager_request(state, "agent_manager.links", body).await;
    read.unwrap()["links"].clone()
}

async fn move_on_server(
    state: &ServiceState,
    profile: &str,
    agent_id: &str,
    choice: Value,
) -> Result<Value, BackendDispatchError> {
    manager_request(
        state,
        "agent_manager.choose",
        json!({
            "schemaVersion": 1,
            "profileId": profile,
            "agentIds": [agent_id],
            "managerChoice": choice,
        }),
    )
    .await
}

/// Whether this computer has the server's agent `worker` under its own agent
/// `lead`, by `profile`.
async fn nested(state: &ServiceState, profile: &str) -> bool {
    let links = server_links(state, profile, &["worker"]).await;
    let lead = json!([{ "agentId": "worker", "managerChoice": { "agentId": "lead" } }]);
    assert!(links == lead || links == json!([]), "{links}");
    links == lead
}

async fn nest(state: &ServiceState, profile: &str) {
    move_on_server(state, profile, "worker", json!({ "agentId": "lead" }))
        .await
        .unwrap();
}

const HOME: &str = "/tmp/d.1000/b.aaaaaaaaaaaaaaaa";

/// `remote-a` and `remote-b`, two hosts' profiles, pinned to a backend of
/// `home` each as `[generation of a, generation of b]`.
fn pin_servers(state: &ServiceState, home: &str, [a, b]: [&str; 2]) {
    let mut other = remote_profile("remote-b", false);
    other["transport"]["host"] = json!(GPU);
    // Every backend names itself alike.
    let profile = |mut profile: Value, generation: &str| {
        profile["expected"]["backendId"] = json!("dure-local");
        pinned(profile, home, generation)
    };
    replace_catalog_profiles(
        &state.home,
        vec![
            local_profile(&crate::fixture_stream::endpoint(
                &state.home,
                "backend.sock",
            )),
            profile(remote_profile("remote-a", false), a),
            profile(other, b),
        ],
    );
}

/// This computer with an agent `lead`, and two servers' profiles.
async fn with_servers() -> (tempfile::TempDir, ServiceState) {
    let (root, state, _, _) = fixture(Vec::new()).await;
    known_agent(&state, "lead", "project-one").await;
    profiles_on_two_hosts(&state);
    (root, state)
}

/// Issue #2823: an agent of a server goes under one of this computer's and
/// out again, by this computer's record, which its clients are told of. The
/// manager has to be an agent here, and the server keeps its own top level.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn an_agent_of_a_server_goes_under_one_of_this_computers() {
    let (_root, state) = with_servers().await;
    let mut changes = state
        .agent_manager_changes
        .feed_with_coalesce(Duration::ZERO);
    let moved = move_on_server(&state, "remote-a", "worker", json!({ "agentId": "lead" }));
    assert_eq!(
        moved.await.unwrap(),
        json!({
            "schemaVersion": 1,
            "managerChoice": { "agentId": "lead" },
            "agents": [{ "agentId": "worker", "changed": true }],
        })
    );
    let worker = AgentChangeEvent::Changed(vec![AgentIdV1::new("worker").unwrap()]);
    assert_eq!(changes.next().await.unwrap(), worker);
    assert!(nested(&state, "remote-a").await && !nested(&state, "remote-b").await);

    for (choice, code) in [
        (
            json!({ "agentId": "nobody-here" }),
            "agent_manager_manager_not_found",
        ),
        (json!({ "topLevel": true }), "agent_manager_request_invalid"),
    ] {
        let refusal = refused(move_on_server(&state, "remote-a", "worker", choice).await);
        assert_eq!(refusal, code);
    }
    for (profile, code) in [
        ("local", "client_link_profile_not_remote"),
        ("nowhere", "client_link_profile_unavailable"),
    ] {
        let choice = json!({ "agentId": "lead" });
        assert_eq!(
            refused(move_on_server(&state, profile, "worker", choice).await),
            code
        );
    }
    assert!(nested(&state, "remote-a").await);

    for changed in [true, false] {
        let back = move_on_server(&state, "remote-a", "worker", json!({ "runParent": true }));
        assert_eq!(back.await.unwrap()["agents"][0]["changed"], changed);
    }
    assert!(!nested(&state, "remote-a").await);
}

/// A server can have an agent with the ID of one here: what is recorded of
/// the one changes nothing of the other.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_servers_agent_with_an_id_of_this_computers_changes_nothing_here() {
    let (_root, state) = with_servers().await;
    known_agent(&state, "worker", "project-one").await;
    choose(&state, &["worker"], json!({ "topLevel": true }))
        .await
        .unwrap();
    nest(&state, "remote-a").await;
    let here = async || {
        let body = json!({ "schemaVersion": 1, "agentIds": ["worker"] });
        let read = manager_request(&state, "agent_manager.links", body).await;
        read.unwrap()["links"].clone()
    };
    let top = json!([{ "agentId": "worker", "managerChoice": { "topLevel": true } }]);
    assert_eq!(here().await, top);
    let worker = AgentIdV1::new("worker").unwrap();
    let manager = crate::agent_manager::manager_of(&state.store, &worker).await;
    assert_eq!(manager.unwrap(), None);
    choose(&state, &["worker"], json!({ "runParent": true }))
        .await
        .unwrap();
    assert!(nested(&state, "remote-a").await);
}

/// An update serves a new generation at a socket of its own name, and the
/// profile is pinned to that: it keeps the server's ID and what is under it.
/// Pointed at another Dure home or host, or pinning another key, it loses
/// both, also once it points back.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_move_outlives_an_update_of_the_server_and_no_other_move_of_its_profile() {
    let (_root, state) = with_servers().await;
    let generation = || random_generation().unwrap();
    let (before, after, other) = (generation(), generation(), generation());
    let server_id = async || {
        let servers = state.store.remote_servers().await.unwrap();
        servers.first().map(|server| server.server_id.clone())
    };
    pin_servers(&state, HOME, [&before, &other]);
    for elsewhere in ["another home", "another key", "another host"] {
        nest(&state, "remote-a").await;
        let first = server_id().await;
        pin_servers(&state, HOME, [&after, &other]);
        assert!(nested(&state, "remote-a").await, "{elsewhere}");
        assert_eq!(server_id().await, first);
        match elsewhere {
            "another home" => {
                let home = "/tmp/d.1000/b.bbbbbbbbbbbbbbbb";
                pin_servers(&state, home, [&after, &other]);
            }
            "another key" => pin_keys(&state, "remote-a", HOST, &[OTHER_KEY]),
            _ => {
                let mut moved = remote_profile("remote-a", false);
                moved["transport"]["host"] = json!("other.example.test");
                replace_catalog_profiles(&state.home, vec![moved]);
            }
        }
        assert!(!nested(&state, "remote-a").await, "{elsewhere}");
        assert_eq!(server_id().await, None);
        pin_keys(&state, "remote-a", HOST, &[HOST_KEY]);
        pin_servers(&state, HOME, [&before, &other]);
        assert!(!nested(&state, "remote-a").await, "{elsewhere}");
    }
}

/// A profile that was removed and added again, pointing where it did, has
/// none of what was kept for it, whether this backend ran meanwhile or not.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_removed_profile_takes_its_moves_along() {
    let (_root, state) = with_servers().await;
    nest(&state, "remote-a").await;
    record_removals(&state.home, &["remote-a"]);
    assert!(!nested(&state, "remote-a").await);
    assert_eq!(state.store.remote_servers().await.unwrap(), []);
}

/// Two profiles of one backend show the same moves. They are of one only when
/// each's server proves itself to the other and serves it: not two Dure homes
/// of one account, and not where one pins a key the other doesn't.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn profiles_of_one_server_share_its_moves() {
    const BOTH: [(&str, &str); 2] = [HOST_KEY, OTHER_KEY];
    let one = random_generation().unwrap();
    let two = random_generation().unwrap();
    for (generations, keys, shared) in [
        ([&one, &one], &BOTH[..1], true),
        ([&one, &two], &BOTH[..1], false),
        ([&one, &one], &BOTH[1..], false),
        ([&one, &one], &BOTH[..], false),
    ] {
        let (_root, state) = with_servers().await;
        pin_keys(&state, "remote-b", GPU, keys);
        pin_servers(&state, HOME, [&generations[0][..], &generations[1][..]]);
        nest(&state, "remote-a").await;
        assert_eq!(nested(&state, "remote-b").await, shared);
        // Showing the move was enough to join the ID. Where they are two
        // servers, a move there gets its own, and the first's stays as it was.
        if !shared {
            nest(&state, "remote-b").await;
        }
        let servers = state.store.remote_servers().await.unwrap();
        assert_eq!(servers[0].server_id == servers[1].server_id, shared);
        assert!(nested(&state, "remote-a").await);
        // It stays with the profile that is left, which one added again for
        // the same server joins, and goes with the last of them.
        if shared {
            record_removals(&state.home, &["remote-a"]);
            assert!(nested(&state, "remote-a").await && nested(&state, "remote-b").await);
            record_removals(&state.home, &["remote-a", "remote-b"]);
            assert!(!nested(&state, "remote-a").await && !nested(&state, "remote-b").await);
            assert_eq!(state.store.remote_servers().await.unwrap(), []);
        }
    }
}

/// An app of the version before asks this backend for the recorded Runs by
/// an operation that is gone. It reads that refusal as a backend that keeps
/// none, and leaves each nested Run where it last showed it (#2823).
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn an_app_of_the_version_before_is_told_the_old_read_is_unsupported() {
    let (_root, state) = with_servers().await;
    let mut wire = orchestration_backend_request(&state, "client_link.runs", "", Value::Null);
    wire.operation = "client_link.runs".into();
    wire.expected.required_capabilities = vec!["client_link.v1".into()];
    wire.body = json!({ "schemaVersion": 1, "agentIds": ["worker"] });
    let refusal = dispatch(&state, &wire).await;
    assert_eq!(refused(refusal), "backend_operation_unsupported");
}
