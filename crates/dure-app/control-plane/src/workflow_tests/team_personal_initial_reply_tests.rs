//! The real Run journal and Work store, with a completed native turn fixture.
use super::*;
use crate::agent_final_response::turn::Completed;
use crate::phone_hub::personal_replies::answer;
use crate::phone_hub::{personal_ops, personal_replies};
use crate::workflow_tests::{
    child_result_delivery_tests as children, kept_notice_tests, team_personal_tests,
};

fn first_turn(run: &dure_app::AgentSpawnJournalReceiptV1) -> Completed {
    Completed {
        key: "native:first-provider-prompt-id".into(),
        started_at_ms: Some(run.created_at_ms),
        finished_at_ms: Some(run.updated_at_ms + 1),
        inputs: Vec::new(),
        inputs_complete: true,
        response: Some("The release notes are ready.".into()),
        chat_turn_id: None,
        initial_prompt_digest: run.plan.request.prompt_digest.clone(),
    }
}

pub(in crate::workflow_tests) async fn assert_personal_start(state: &ServiceState, sent: &Value) {
    assert_eq!(sent["receipt"]["state"], "succeeded", "{sent}");
    let run: dure_app::AgentSpawnJournalReceiptV1 =
        serde_json::from_value(sent["receipt"].clone()).unwrap();
    assert!(run.plan.request.parent_agent.is_some());
    // No separate initial rename here. The start itself must protect the person's name.
    let agent = &run.plan.agent_id;
    let names = state
        .store
        .given_agent_names(std::slice::from_ref(agent))
        .await
        .unwrap();
    assert_eq!(names[0].1.as_deref(), Some("Release notes"));
    let other = dure_app::AgentNameInputV1::new("Other").unwrap();
    assert_eq!(
        state
            .store
            .rename_agent(agent, Some(&other), dure_app::AgentNamedByV1::Agent, false)
            .await
            .unwrap(),
        dure_app::AgentRenameV1::NamedByPerson
    );

    let kept = &sent["conversation"];
    assert_eq!(kept["seq"], 1, "{sent}");
    let conversation = &kept["conversation"];
    let (opened, home) = personal_ops::opened(state, None).await.unwrap();
    assert!(
        answer(state, &opened, &home, agent, &first_turn(&run))
            .await
            .unwrap()
    );
    let page = kept_notice_tests::recent(state).await;
    let row = &page["items"][0];
    assert_eq!(row["conversation"], *conversation);
    assert_eq!(row["unread"], 1);
    let kept = messages(state, conversation.clone()).await;
    assert_eq!(kept.len(), 2);
    assert_eq!(kept[0]["author"], json!(opened.person));
    assert_eq!(kept[0]["body"], "Write release notes");
    assert_eq!(kept[1]["body"], "The release notes are ready.");
}

#[tokio::test]
async fn a_person_in_work_keeps_their_note_and_reply_when_they_choose_reports_to() {
    let folder = tempfile::tempdir().unwrap();
    for place in [
        json!({"kind":"folder","path":folder.path()}),
        json!({"kind":"no_project"}),
    ] {
        let (_root, state, _, _) = backend().await;
        trust_in_codex(&state.home, folder.path());
        let mut request = note("reports", place);
        request["parentClaim"] = json!({"agentId":"agent-lead"});
        request["name"] = json!("Release notes");
        let sent = start(&state, request).await.unwrap();
        assert_personal_start(&state, &sent).await;
    }
}

#[tokio::test]
async fn a_replay_uses_its_own_place_until_the_person_has_a_note() {
    let (_root, state, launcher, _) = backend().await;
    let repo = children::register_child_project(&state).await;
    let mut request = note(
        "replay",
        json!({"kind":"project","projectId":"child-result-project"}),
    );
    request["parentClaim"] = json!({"agentId":"agent-lead"});
    request["name"] = json!("Release notes");
    let mut preview = request.clone();
    preview["prepareOnly"] = json!(true);
    let planned = start(&state, preview).await.unwrap();
    assert!(planned["conversation"].is_null());
    let mut desktop = request.clone();
    desktop["place"] = json!({"kind":"folder","path":repo.path()});
    let sent = start(&state, desktop).await.unwrap();
    assert_eq!(planned["receipt"]["plan"], sent["receipt"]["plan"]);
    assert_personal_start(&state, &sent).await;
    let again = start(&state, request).await.unwrap();
    assert_eq!(again["conversation"], sent["conversation"]);
    assert_eq!(launcher.requests().len(), 1);
}

#[tokio::test]
async fn a_child_reports_to_its_parent_without_a_work_message_or_alert() {
    use crate::child_result_delivery::{self, ChildParent, ChildResultDeliveries};
    use children::{PARENT_SESSION, PARENT_WORKSPACE};

    let (root, mut state, _, wakes) = backend().await;
    state.phone_hub.notices = crate::phone_hub::notices::Notices::new(root.path(), true);
    let (_subscriber, mut alerts) = state.phone_hub.notices.join().unwrap();
    let (context, _) = prepare_exact_session_run(&state).await;
    // Only the recorded plan knows the agent in this pane.
    let mut request = cli_note("from-pane", &root);
    request["parentClaim"] =
        json!({"session":{"sessionId":PARENT_SESSION,"workspaceId":PARENT_WORKSPACE}});
    let sent = start(&state, request).await.unwrap();
    assert_eq!(sent["receipt"]["state"], "succeeded");
    let run = recorded(&state, "from-pane").await;
    let coordinator = AgentIdV1::new("coordinator-1").unwrap();
    assert_eq!(
        run.plan.request.parent_agent.as_ref().unwrap().agent_id,
        coordinator
    );
    let parent = ChildParent::Agent {
        agent_id: coordinator,
        session: run.plan.request.parent.clone(),
    };
    let agent = &run.plan.agent_id;
    let authority = state
        .store
        .agent_checkpoint_binding_authority(agent)
        .await
        .unwrap()
        .unwrap();
    children::report_child(&state, &authority, "ready", "waiting", ("none", None), "1");
    child_result_delivery::tick(&state, &mut ChildResultDeliveries::new(&state))
        .await
        .unwrap();
    let id = child_result_delivery::interaction_id(
        &run.operation_id,
        &parent,
        &format!("turn_completed:{}:1", authority.terminal_epoch),
    );
    let report = children::parent_message(&state, &context, &id).await;
    assert_eq!(
        report["common"]["title"],
        "write-release-notes finished a turn"
    );
    assert_eq!(wakes.requests()[0].session.session_id, PARENT_SESSION);

    let (opened, home) = personal_ops::opened(&state, None).await.unwrap();
    let turn = first_turn(&run);
    assert!(!answer(&state, &opened, &home, agent, &turn).await.unwrap());
    assert!(matches!(
        alerts.try_recv(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty)
    ));
    assert!(
        !personal_replies::answers_a_work_message(&state, agent, &turn)
            .await
            .unwrap()
    );
    assert!(
        personal_replies::discover(&opened, &home)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        personal_replies::recent_agents(&opened, &home)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(!agent_start::note_exists(&state, &run).await.unwrap());
    assert_eq!(sent.get("conversation"), Some(&Value::Null));
    assert!(is_here(&state, &run).await);
}

#[tokio::test]
async fn a_child_answers_the_person_only_once_it_takes_their_message() {
    check_first_message(true).await;
    check_first_message(false).await;
}

async fn check_first_message(during_first_turn: bool) {
    use crate::agent_final_response::turn::Input;
    use crate::phone_hub::personal_route::{Route, Runtimes, pass};
    use dure_provider_profile::transcript::{final_turn::InputOrigin, inbox_wake::InboxWake};
    use team_personal_tests::{command, post, request};

    let (root, state, _, wakes) = backend().await;
    start(&state, child_note("during", &root)).await.unwrap();
    let run = recorded(&state, "during").await;
    let agent = &run.plan.agent_id;
    let authority = state
        .store
        .agent_checkpoint_binding_authority(agent)
        .await
        .unwrap()
        .unwrap();
    // Register the child's exact terminal inbox as the provider integration does.
    let mut body = existing_session_run_body();
    let session = run
        .completed
        .iter()
        .find_map(|stage| match &stage.evidence {
            dure_app::AgentSpawnStageEvidenceV1::RuntimeLaunch { session, .. } => Some(session),
            _ => None,
        })
        .unwrap();
    body["session"] = json!(session);
    state
        .store
        .converge_agent_checkpoint_provider_conversation(&authority, "child-conversation")
        .await
        .unwrap();
    let (activity, count) = if during_first_turn {
        ("working", "0")
    } else {
        ("waiting", "1")
    };
    children::report_child(&state, &authority, "ready", activity, ("none", None), count);
    let created = invoke_orchestration(&state, "child-inbox", "run.create", body).await;
    assert_eq!(created["method"], "run.create", "{created}");
    let opened_dm = request(
        &state,
        "team.personal_open",
        json!({"schemaVersion":1,"agentId":agent}),
    )
    .await
    .unwrap();
    let dm = opened_dm["conversation"].clone();
    let conversation = serde_json::from_value(dm.clone()).unwrap();
    command(
        &state,
        None,
        &post(&conversation, "What changed?", "question"),
    )
    .await
    .unwrap();
    let (opened, home) = personal_ops::opened(&state, None).await.unwrap();
    let mut turn = first_turn(&run);
    assert!(!answer(&state, &opened, &home, agent, &turn).await.unwrap());
    let passed = pass(&state, &opened, &mut Route::default(), &Runtimes)
        .await
        .unwrap();
    assert_eq!(wakes.requests().len(), 1, "{passed:?}");
    let wake = InboxWake::read(&wakes.requests()[0].handoff).unwrap();
    assert!(!answer(&state, &opened, &home, agent, &turn).await.unwrap());
    if !during_first_turn {
        turn.key = "native:next-turn".into();
        turn.initial_prompt_digest = None;
    }
    turn.finished_at_ms = Some(crate::now_ms().unwrap());
    turn.inputs.push(Input {
        taken: true,
        client_message_id: None,
        origin: InputOrigin::InboxWake(wake),
    });
    assert!(answer(&state, &opened, &home, agent, &turn).await.unwrap());
    let kept = messages(&state, dm).await;
    assert_eq!(kept.len(), 2);
    assert_eq!(kept[0]["body"], "What changed?");
    assert_eq!(kept[1]["body"], "The release notes are ready.");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_child_can_open_work_with_a_question() {
    let (root, mut state, _, _) = backend().await;
    state.phone_hub.notices = crate::phone_hub::notices::Notices::new(root.path(), true);
    let state = Arc::new(state);
    start(&state, child_note("asks", &root)).await.unwrap();
    let run = recorded(&state, "asks").await;
    let ask = kept_notice_tests::asking(run.plan.agent_id.as_str(), "Which way?");
    let reply = kept_notice_tests::notify(&state, ask).await;
    let kept = &reply["result"]["kept"];
    assert_eq!(kept["seq"], 1, "{reply}");
    let page = messages(&state, kept["conversation"].clone()).await;
    assert_eq!(page[0]["body"], "Which way?");
    assert_eq!(page[0]["ask"]["state"], "open");
}

#[tokio::test]
async fn replay_settles_a_childs_first_note_kept_before_the_update() {
    use dure_team::id::{AgentRef, ClientId};

    let (root, state, _, _) = backend().await;
    let mut request = child_note("old-key", &root);
    request["name"] = json!("Release notes");
    let mut plan = request.clone();
    plan["prepareOnly"] = json!(true);
    start(&state, plan).await.unwrap();
    let run = recorded(&state, "old-key").await;
    let agent = &run.plan.agent_id;
    let (opened, home) = personal_ops::opened(&state, None).await.unwrap();
    let kept = opened
        .keep_start_note(
            &home,
            AgentRef::new(agent.as_str()).unwrap(),
            run.plan.request.agent_name.clone(),
            request["note"].as_str().unwrap().into(),
            Vec::new(),
            ClientId::new(format!("start-{}", run.operation_id.as_str())).unwrap(),
        )
        .await
        .unwrap();
    let crate::team::Decided::Done((conversation, seq)) = kept else {
        panic!("note refused")
    };
    let sent = start(&state, request).await.unwrap();
    assert_eq!(
        sent["conversation"],
        json!({"conversation":conversation,"seq":seq})
    );
    let applied = recorded(&state, "old-key").await;
    let names = state
        .store
        .given_agent_names(std::slice::from_ref(agent))
        .await
        .unwrap();
    assert_eq!(names[0].1.as_deref(), Some("Release notes"));
    // An old note doesn't make this a name given by the person.
    let other = dure_app::AgentNameInputV1::new("Other").unwrap();
    assert_eq!(
        state
            .store
            .rename_agent(agent, Some(&other), dure_app::AgentNamedByV1::Agent, false)
            .await
            .unwrap(),
        dure_app::AgentRenameV1::Renamed { changed: true }
    );
    assert!(
        answer(&state, &opened, &home, agent, &first_turn(&applied))
            .await
            .unwrap()
    );
    assert_eq!(messages(&state, json!(conversation)).await.len(), 2);
}

#[tokio::test]
async fn taking_the_first_note_wakes_reply_discovery_after_launch() {
    use dure_team::id::{AgentRef, ClientId, HomeId};
    use futures_util::FutureExt as _;

    let root = tempfile::tempdir().unwrap();
    let lock = crate::phone_hub::test_support::host_lock(root.path());
    let workspace = crate::team::PersonalWorkspace::open(
        crate::team::TeamHome::personal_in(root.path()),
        &lock,
        crate::team::system_clock(),
        false,
        |_, _| crate::team::SecretState::Unknown,
        |_, _| {},
    );
    let opened = workspace.opened().await.unwrap();
    let home = HomeId::new("initial-note-home").unwrap();
    let agent = AgentRef::new("initial-note-agent").unwrap();
    let client = ClientId::new("start-initial-note").unwrap();
    let kept = opened
        .keep_start_note(
            &home,
            agent.clone(),
            "First note".into(),
            "Prepare the release".into(),
            Vec::new(),
            client.clone(),
        )
        .await
        .unwrap();
    assert!(matches!(kept, crate::team::Decided::Done(_)));
    let wake = workspace.route_wake();
    assert!(wake.notified().now_or_never().is_some());
    assert!(wake.notified().now_or_never().is_none());

    // Discovery may already have run while no runtime existed. Taking the
    // held input must wake discovery again, without another delivery.
    let before = opened.start_note(client.clone()).await.unwrap();
    opened
        .finish_start_note(&home, client.clone(), dure_team::host::Settlement::Taken)
        .await
        .unwrap();
    assert!(wake.notified().now_or_never().is_some());
    assert_eq!(opened.start_note(client).await.unwrap(), before);
    assert!(
        opened
            .pending(&home, None, 20, Default::default())
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        crate::phone_hub::personal_replies::discover(&opened, &home)
            .await
            .unwrap(),
        std::collections::BTreeSet::from([agent])
    );
    assert!(wake.notified().now_or_never().is_none());
    workspace.close().await;
}

#[tokio::test]
async fn the_first_run_answer_returns_to_its_kept_note_without_redelivering_it() {
    let (_root, state, launcher, deliverer) = backend().await;
    let sent = start(&state, note("initial-reply", json!({"kind":"no_project"})))
        .await
        .unwrap();
    let receipt: dure_app::AgentSpawnJournalReceiptV1 =
        serde_json::from_value(sent["receipt"].clone()).unwrap();
    let (opened, home) = crate::phone_hub::personal_ops::opened(&state, None)
        .await
        .unwrap();
    let launches = launcher.requests().len();
    let deliveries = deliverer.requests().len();
    let mut turn = first_turn(&receipt);
    turn.initial_prompt_digest = None;
    assert!(
        !answer(&state, &opened, &home, &receipt.plan.agent_id, &turn)
            .await
            .unwrap(),
        "a later turn cannot inherit the initial note"
    );
    turn.initial_prompt_digest = Some(dure_app::AgentSpawnPromptDigestV1::sha256("another prompt"));
    assert!(
        !answer(&state, &opened, &home, &receipt.plan.agent_id, &turn)
            .await
            .unwrap()
    );
    turn.initial_prompt_digest = receipt.plan.request.prompt_digest.clone();
    assert!(
        answer(&state, &opened, &home, &receipt.plan.agent_id, &turn)
            .await
            .unwrap()
    );
    assert!(
        crate::phone_hub::personal_replies::answers_a_work_message(
            &state,
            &receipt.plan.agent_id,
            &turn,
        )
        .await
        .unwrap(),
        "answer alerts still recognize the Work input after it was answered"
    );
    drop(opened);
    state.phone_hub.shutdown().await;
    state.phone_hub.host(Weak::new()).await.unwrap();
    let (opened, home) = crate::phone_hub::personal_ops::opened(&state, None)
        .await
        .unwrap();
    assert!(
        !answer(&state, &opened, &home, &receipt.plan.agent_id, &turn)
            .await
            .unwrap()
    );
    let kept = messages(&state, sent["conversation"]["conversation"].clone()).await;
    assert_eq!(kept.len(), 2);
    assert_eq!(kept[1]["body"], "The release notes are ready.");
    assert_eq!(launcher.requests().len(), launches);
    assert_eq!(deliverer.requests().len(), deliveries);
}
