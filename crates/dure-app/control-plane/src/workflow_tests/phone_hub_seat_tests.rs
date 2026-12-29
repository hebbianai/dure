//! The backend's phone hub seats this backend's running agents that the
//! screen's sidebar does not place, such as one started while the app was
//! closed, so a phone that remembers the sidebar lists them (#1246).
use super::child_result_delivery_tests::{chat_coordinator, spawn_child_linked_to};
use super::native_session_lookup_tests::{seed_agent, seed_native_owner};
use super::phone_hub_chat_tests::hosted;
use super::*;
use dure_app::{AgentManagerChoiceRecordV1, AgentManagerChoiceV1};
use dure_hub_protocol::catalog::SessionPresentation;
use dure_phone_hub::layout::{SessionPlacement, SidebarLayout};
use dure_phone_hub::seats::{RowManager, SessionKey, UNOPENED_DESKTOP, UnplacedAgent};

/// The sidebar as the screen published it while the app was open: one
/// agent in a pane, so no group for agents it has not opened.
fn sidebar_before() -> SidebarLayout {
    let seat = SessionPlacement {
        desktop: "Workspace".into(),
        project: "dure".into(),
        title: "Open lead".into(),
        order: 0,
        branch: Some("main".into()),
        presentation: Some(SessionPresentation {
            agent_id: Some("agent-open".into()),
            display_state: Some("working".into()),
            ..SessionPresentation::default()
        }),
    };
    SidebarLayout {
        placements: [("session-open".to_string(), seat)].into(),
        desktop_order: vec!["Workspace".into()],
        ..SidebarLayout::default()
    }
}

/// A chat agent the screen never placed is on the phone, in the group the
/// desktop gives an agent it has not opened, beside the sidebar's own seats.
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn a_chat_agent_nobody_placed_is_seated_beside_the_kept_sidebar() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let (_conversation, _provider) = chat_coordinator(&state).await;
    let (state, phone) = hosted(state).await;
    let kept = state.phone_hub.kept_layout().await.expect("the hub hosts");
    kept.publish(sidebar_before());
    kept.screen_left();

    let catalog = phone.catalog().await;

    let layout = catalog.layout.expect("the kept sidebar reaches the phone");
    assert_eq!(layout.desktop_order, ["Workspace", UNOPENED_DESKTOP]);
    assert_eq!(layout.placements["session-open"].desktop, "Workspace");
    let seat = &layout.placements["chat-coordinator"];
    assert_eq!((seat.desktop.as_str(), seat.order), (UNOPENED_DESKTOP, 0));
    let listed = &catalog.chat_sessions[0];
    assert_eq!(listed.agent_id, "chat-coordinator");
    assert_eq!(listed.display_title.as_deref(), Some("Chat coordinator"));
    let presentation = listed
        .presentation
        .as_ref()
        .expect("its seat's presentation");
    assert_eq!(presentation.agent_id.as_deref(), Some("chat-coordinator"));
    assert_eq!(presentation.provider.as_deref(), Some("codex"));
    assert_eq!(presentation.display_state, None);
    state.phone_hub.shutdown().await;
}

/// A name given while the app is closed, as `dure runs rename` gives it, is
/// what the phone shows (#1978): on a row the sidebar kept, whose title is as
/// old as the screen that left it, and on one no screen placed. While a screen
/// is attached its title stands, since it may have a name this backend is
/// still to hear.
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn a_name_given_while_the_app_is_closed_reaches_the_phone() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let (_conversation, _provider) = chat_coordinator(&state).await;
    let (state, phone) = hosted(state).await;
    let title = async || {
        let catalog = phone.catalog().await;
        assert_eq!(catalog.chat_sessions[0].agent_id, "chat-coordinator");
        catalog.chat_sessions[0].display_title.clone().unwrap()
    };
    let rename = async |name: &str| {
        super::agent_name_tests::rename(&state, "chat-coordinator", name, None)
            .await
            .unwrap();
    };
    assert_eq!(title().await, "Chat coordinator", "nobody named it");
    rename("Phone messages").await;
    assert_eq!(title().await, "Phone messages", "with no sidebar");

    let kept = state.phone_hub.kept_layout().await.expect("the hub hosts");
    kept.publish(sidebar_before());
    kept.screen_left();
    assert_eq!(title().await, "Phone messages", "with no seat");

    let mut sidebar = sidebar_before();
    let seat = &sidebar.placements["session-open"];
    let seat = SessionPlacement {
        title: "Login fix".into(),
        presentation: Some(SessionPresentation {
            agent_id: Some("chat-coordinator".into()),
            ..SessionPresentation::default()
        }),
        ..seat.clone()
    };
    sidebar.placements.insert("chat-coordinator".into(), seat);
    kept.publish(sidebar);
    assert_eq!(title().await, "Login fix", "as the open app shows it");
    kept.screen_left();
    rename("Release notes").await;
    assert_eq!(title().await, "Release notes", "over the title it left");
    let record = state
        .store
        .agent(&AgentIdV1::new("chat-coordinator").unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        state.phone_hub.agent_name(&state.store, record).await,
        "Release notes",
        "a notice names it the same"
    );
    state.phone_hub.shutdown().await;
}

/// A terminal agent is named by the session its current binding names, with
/// the name its Run was given, its project and its lead. A session no Agent
/// is bound to, and an id that names no agent, are no agents.
#[tokio::test(flavor = "multi_thread")]
async fn a_terminal_agent_is_named_by_its_current_session_with_its_project_and_lead() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    seed_native_owner(&state, "agent-worker", "session-worker", "workspace-worker").await;
    seed_agent(&state, "agent-lead").await;
    state
        .store
        .put_agent_manager_choices(&[AgentManagerChoiceRecordV1 {
            schema_version: 1,
            agent_id: AgentIdV1::new("agent-worker").unwrap(),
            manager_choice: AgentManagerChoiceV1::Agent(AgentIdV1::new("agent-lead").unwrap()),
            updated_at_ms: 4,
        }])
        .await
        .unwrap();
    let state = Arc::new(state);
    let agents = crate::phone_hub::PhoneHubService::unplaced_agents(Arc::downgrade(&state));
    let session = |session_id: &str| SessionKey {
        session_id: session_id.into(),
        workspace_id: "workspace-worker".into(),
    };
    let unknown_chat = dure_phone_hub::layout::ChatAgent {
        runs_on: None,
        agent_id: "agent-nobody".into(),
        backend_profile_id: "local".into(),
        provider_id: "claude".into(),
        name: None,
        rest: None,
        ended: false,
    };

    let found = tokio::task::spawn_blocking(move || {
        agents.find(
            &[session("session-worker"), session("session-unbound")],
            &[unknown_chat],
            Duration::from_secs(5),
        )
    })
    .await
    .unwrap();

    assert_eq!(
        found,
        [UnplacedAgent {
            key: "session-worker".into(),
            agent_id: "agent-worker".into(),
            title: "agent-worker".into(),
            project: "Lookup".into(),
            provider: "claude".into(),
            manager: Some(RowManager::Agent("agent-lead".into())),
        }]
    );
}

/// A worker started from a plain shell is managed by that shell's row. The
/// rule every backend reader follows for a managing Agent names none.
#[tokio::test(flavor = "multi_thread")]
async fn a_worker_started_from_a_plain_shell_is_managed_by_that_shells_row() {
    let (_root, mut state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    make_fixture_mutation_authority(&mut state);
    let (receipt, _repository) = spawn_child_linked_to(
        &state,
        json!({ "parent": { "sessionId": "plain-shell", "workspaceId": "shell-workspace" } }),
    )
    .await;
    let worker = receipt.plan.agent_id.clone();

    assert_eq!(
        crate::agent_manager::row_manager_of(&state.store, &worker)
            .await
            .unwrap(),
        Some(crate::agent_manager::RowManager::Session(
            "plain-shell".into()
        ))
    );
    assert_eq!(
        crate::agent_manager::manager_of(&state.store, &worker)
            .await
            .unwrap(),
        None
    );
}

/// An agent the app launched lives in a bootstrap project, whose name is the
/// runtime workspace it was made for, and whose folder is that of the first
/// agent made there, here a worktree. Each agent's seat is named by the folder
/// of the repository it works in instead, as the desktop names a project by
/// its folder, and one that works in no repository by its own folder.
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_in_a_bootstrap_project_is_listed_under_its_repositorys_folder() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let checkouts = tempfile::tempdir().unwrap();
    let repository = checkouts.path().join("dure");
    let worktree = repository.join(".worktrees/fix-menu");
    let linked = repository.join(".git/worktrees/fix-menu");
    let notes = checkouts.path().join("notes");
    std::fs::create_dir_all(&linked).unwrap();
    std::fs::create_dir_all(&notes).unwrap();
    std::fs::create_dir_all(&worktree).unwrap();
    std::fs::write(
        worktree.join(".git"),
        format!("gitdir: {}\n", linked.display()),
    )
    .unwrap();
    std::fs::write(linked.join("commondir"), "../..\n").unwrap();
    let project_id = dure_app::agent_bootstrap_project_id("runtime-workspace").unwrap();
    state
        .store
        .upsert_project(&ProjectRecordV1 {
            project_id: project_id.clone(),
            root_path: worktree.display().to_string(),
            display_name: "runtime-workspace".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    let mut chats = Vec::new();
    for (agent, folder) in [
        ("worktree-agent", &worktree),
        ("checkout-agent", &repository),
        ("folder-agent", &notes),
    ] {
        let workspace_id = WorkspaceIdV1::new(format!("agent-workspace:{agent}")).unwrap();
        state
            .store
            .upsert_workspace(&WorkspaceRecordV1 {
                workspace_id: workspace_id.clone(),
                project_id: project_id.clone(),
                root_path: folder.display().to_string(),
                base_commit_sha: None,
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .await
            .unwrap();
        state
            .store
            .upsert_agent(&AgentRecordV1 {
                agent_id: AgentIdV1::new(agent).unwrap(),
                workspace_id,
                provider_id: ProviderIdV1::new("claude").unwrap(),
                display_name: agent.into(),
                created_at_ms: 2,
                updated_at_ms: 2,
            })
            .await
            .unwrap();
        chats.push(dure_phone_hub::layout::ChatAgent {
            runs_on: None,
            agent_id: agent.into(),
            backend_profile_id: "local".into(),
            provider_id: "claude".into(),
            name: None,
            rest: None,
            ended: false,
        });
    }
    let state = Arc::new(state);
    let agents = crate::phone_hub::PhoneHubService::unplaced_agents(Arc::downgrade(&state));

    let found =
        tokio::task::spawn_blocking(move || agents.find(&[], &chats, Duration::from_secs(5)))
            .await
            .unwrap();

    let named: Vec<_> = found
        .iter()
        .map(|agent| (agent.title.as_str(), agent.project.as_str()))
        .collect();
    assert_eq!(
        named,
        [
            ("checkout-agent", "dure"),
            ("folder-agent", "notes"),
            ("worktree-agent", "dure")
        ]
    );
}
