use super::*;
use crate::workflow_tests::child_result_delivery_tests::{
    apply_registered_child, register_child_project,
};

const CODEX: &str = r#"#!/bin/sh
if [ "$1" = --version ]; then echo codex-cli 0.179.0; exit; fi
cat > /dev/null
echo '{"type":"thread.started","thread_id":"889433a9-049b-4b5a-af2f-8a8be49e0a34"}'
echo '{"type":"turn.started"}'
echo '{"type":"turn.completed"}'
"#;

fn git(root: &Path, arguments: &[&str]) {
    let done = std::process::Command::new("git")
        .args(arguments)
        .current_dir(root)
        .status()
        .unwrap();
    assert!(done.success(), "{arguments:?}");
}

async fn place(state: &ServiceState, key: &str, provider: &str, login: &Value) -> Value {
    ask_place(state, key, provider, login, json!({})).await
}

/// A start that names no place.
async fn unnamed(state: &ServiceState, key: &str, login: &Value) -> Value {
    ask_place(state, key, "codex", login, json!({ "onlyIfChosen": true })).await
}

/// What New asks the person after a start that stayed here.
async fn offer(state: &ServiceState, provider: &str, login: &Value, busy: bool) -> Value {
    let body = place_body("offer", provider, login);
    let answer = crate::agent_start::cloud_offer_when(state, &body, busy).await;
    answer.unwrap()["offer"].clone()
}

fn place_body(key: &str, provider: &str, login: &Value) -> Value {
    json!({
        "schemaVersion": 1,
        "idempotencyKey": key,
        "providerId": provider,
        "executionProfile": login,
        "accountFixed": false,
        "place": { "kind": "project", "projectId": "child-result-project" },
    })
}

async fn ask_place(
    state: &ServiceState,
    key: &str,
    provider: &str,
    login: &Value,
    more: Value,
) -> Value {
    let mut wire = orchestration_backend_request(state, key, "", Value::Null);
    wire.operation = "agent_spawn.choose_place".into();
    wire.expected.required_capabilities = vec!["agent_spawn.choose_place.v1".into()];
    wire.body = place_body(key, provider, login);
    wire.body
        .as_object_mut()
        .unwrap()
        .extend(more.as_object().unwrap().clone());
    dispatch(state, &wire).await.unwrap()["destination"].clone()
}

/// The same start is told that Codex Cloud never had its task, while nothing
/// else was sent to its agent.
#[tokio::test]
async fn a_start_that_codex_cloud_refused_may_go_on_here() {
    for (script, code) in [
        (
            "echo 'You hit your usage limit' >&2; exit 1",
            Some("cloud_usage_limit"),
        ),
        ("exit 0", None),
    ] {
        let (root, mut state, _, _) = backend().await;
        let _repository = register_child_project(&state).await;
        let codex = format!(
            "#!/bin/sh\nif [ \"$1\" = --version ]; then echo codex-cli 0.179.0; exit; fi\ncat > /dev/null\n{script}\n"
        );
        install_codex_chat(&root, &mut state, &codex);
        let login = json!({ "kind": "provider_default" });
        let child = apply_registered_child(
            &state,
            json!({"worktree": {"kind": "cloud"}, "interactionPreference": null}),
            Some("First"),
        )
        .await;
        assert_eq!(
            child.state,
            dure_app::AgentSpawnJournalStateV1::RetryRequired
        );
        let key = child.plan.request.idempotency_key.clone();
        let answer = place(&state, &key, "codex", &login).await;
        assert_eq!(
            answer["kind"], "cloud",
            "an older client starts it as it was"
        );
        let refused = code.map(|code| {
            json!({ "code": code, "executionProfile": login, "agentId": child.plan.agent_id,
                "operationId": child.operation_id })
        });
        assert_eq!(answer.get("refused"), refused.as_ref());

        // A second message can have brought the task to the cloud.
        let binding = state
            .store
            .agent_interaction_for_agent(&child.plan.agent_id)
            .await
            .unwrap()
            .unwrap();
        let again = dure_app::AgentStartTurnIntentV1 {
            schema_version: 1,
            interaction_session_id: binding.interaction_session_id,
            runtime: binding.runtime,
            turn_id: dure_app::AgentTurnIdV1::new("turn-again").unwrap(),
            client_message_id: dure_app::AgentClientMessageIdV1::new("again").unwrap(),
            input: "First".into(),
            requested_at_ms: crate::now_ms().unwrap(),
        };
        let _ = state
            .agent_conversations
            .start_turn_intent(&again, None)
            .await;
        let answer = place(&state, &key, "codex", &login).await;
        assert_eq!(answer.get("refused"), None);
    }
}

/// Ending the agent that never got its task keeps what the start is told, and
/// the ended start sends nothing any more.
#[tokio::test]
async fn a_refused_agent_can_be_ended_before_its_task_goes_on_here() {
    let (root, mut state, _, _) = backend().await;
    let _repository = register_child_project(&state).await;
    let codex = "#!/bin/sh\nif [ \"$1\" = --version ]; then echo codex-cli 0.179.0; exit; fi\ncat > /dev/null\necho sent >> \"$0.sent\"\necho 'You hit your usage limit' >&2; exit 1\n";
    install_codex_chat(&root, &mut state, codex);
    let login = json!({ "kind": "provider_default" });
    let child = apply_registered_child(
        &state,
        json!({"worktree": {"kind": "cloud"}, "interactionPreference": null}),
        Some("First"),
    )
    .await;
    let key = child.plan.request.idempotency_key.clone();
    let refused = place(&state, &key, "codex", &login).await["refused"].clone();
    assert_eq!(refused["code"], "cloud_usage_limit");

    let call = async |operation: &str, body: Value| {
        let mut wire = orchestration_backend_request(&state, operation, "", Value::Null);
        wire.operation = operation.into();
        wire.expected.required_capabilities = vec![operation.into()];
        wire.body = body;
        dispatch(&state, &wire).await
    };
    let planned = call(
        "dispatch.stop.preview",
        json!({ "schemaVersion": 1, "spawnOperationId": child.operation_id,
            "workspaceDisposition": "preserve" }),
    )
    .await
    .unwrap();
    let ended = call(
        "dispatch.stop.apply",
        json!({ "schemaVersion": 1,
            "operationId": planned["receipt"]["plan"]["operationId"],
            "planToken": planned["receipt"]["plan"]["planToken"],
            "expectedJournalRevision": planned["receipt"]["journalRevision"] }),
    )
    .await
    .unwrap();
    assert_eq!(
        ended["receipt"]["state"]["status"], "workspace_preserved",
        "{ended}"
    );
    assert_eq!(
        place(&state, &key, "codex", &login).await["refused"],
        refused
    );

    let _ = call(
        "agent_spawn.apply",
        json!({ "schemaVersion": 1, "operationId": child.operation_id,
            "planToken": child.plan.plan_token, "expectedLastSequence": child.last_sequence,
            "prompt": "First" }),
    )
    .await;
    let sent = fs::read_to_string(root.path().canonicalize().unwrap().join("codex.sent")).unwrap();
    assert_eq!(sent, "sent\n");
}

/// What Dure last read of the test account's usage.
fn read_usage(home: &Path, used: f64, minutes_ago: i64) {
    let now = crate::now_ms().unwrap() / 1000 - minutes_ago * 60;
    let credits = json!({ "unlimited": false, "balance": "12.5" });
    let read = json!({ "schemaVersion": 1, "snapshots": [{ "credentialId": "acc-test",
        "capturedAt": now, "attemptedAt": now, "error": null, "rateLimits": [{
            "limitId": "codex", "usedPercent": used, "resetsAt": now + 18_000,
            "usedPercentWeekly": used, "weeklyResetsAt": now + 86_400, "credits": credits }] }] });
    fs::write(home.join("codex-usage-snapshots.json"), read.to_string()).unwrap();
}

/// The phone names the cloud before Send, and the computer decides at Send as
/// for any start without a place.
#[tokio::test]
async fn a_start_from_the_phone_follows_the_choice() {
    use dure_hub_protocol::agent_spawn::Ask;
    use dure_phone_hub::permission::PhonePermission;
    let (root, mut state, _, _) = backend().await;
    let repository = register_child_project(&state).await;
    let folder = repository.path();
    // Without an answer from the cloud, nobody knows whether it has the task.
    let silent = "cat > /dev/null\nif [ -e \"$0.silent\" ]; then exit 0; fi\n";
    let codex = CODEX.replacen("cat > /dev/null\n", silent, 1);
    install_codex_chat(&root, &mut state, &codex);
    register_legacy_test_credential(&root, &state).await;
    let provider = ProviderIdV1::new("codex").unwrap();
    let account = state
        .credential_profiles
        .registered_reference(&provider, "acc-test")
        .await
        .unwrap();
    let login = json!({ "kind": "credential_reference",
        "reference_id": account.profile().reference_id,
        "credential_generation": account.profile().credential_generation });
    git(
        folder,
        &["remote", "add", "origin", "https://github.com/owner/name"],
    );
    git(folder, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    let head = "refs/remotes/origin/HEAD";
    git(folder, &["symbolic-ref", head, "refs/remotes/origin/main"]);
    let earlier = json!({ "worktree": { "kind": "cloud", "environmentId": "ws~asenvcfg_saved" },
        "executionProfile": login, "interactionPreference": null });
    apply_registered_child(&state, earlier, Some("First")).await;
    let home = state.credential_profiles.dure_home().to_path_buf();
    read_usage(&home, 40.0, 0);
    state.phone_hub.host(std::sync::Weak::new()).await.unwrap();
    let state = Arc::new(state);
    let ask = async |kind, body| {
        super::phone_new_tests::ask(&state, kind, body, PhonePermission::always()).await
    };
    let choices = json!({ "schemaVersion": 1, "providerId": "codex" });
    let offered = ask(Ask::Offer, choices.clone()).await.unwrap();
    assert_eq!(offered.get("cloudProjects"), None);
    let body = json!({ "schemaVersion": 1, "idempotencyKey": "press-cloud", "note": "First",
        "providerId": "codex", "executionProfile": login, "cloudIfChosen": true,
        "place": { "kind": "project", "projectId": "child-result-project" } });
    let follow = async |mut body: Value| {
        let told = crate::agent_start::follow_choice(&state, &mut body).await;
        assert_eq!(body.get("cloudIfChosen"), None);
        (told, body.get("worktree").cloned())
    };
    assert_eq!(follow(body.clone()).await, (None, None));

    let grant = dure_provider_profile::CloudUseGrant {
        repository: "Owner/Name".into(),
        clouds: vec!["codex".into()],
        at_ms: 1,
    };
    dure_provider_profile::allow_cloud_use(&home, grant).unwrap();
    let offered = ask(Ask::Offer, choices).await.unwrap();
    assert_eq!(offered["cloudProjects"], json!(["child-result-project"]));
    // A phone that can't show the place, and what only a computer can follow.
    let mut older = body.clone();
    older.as_object_mut().unwrap().remove("cloudIfChosen");
    assert_eq!(follow(older).await, (None, None));
    let mut picked = body.clone();
    picked["effort"] = json!("high");
    assert_eq!(follow(picked).await, (None, None));
    fs::write(folder.join("changed"), "changed").unwrap();
    let why = json!({ "reason": "unpublished", "files": 1, "commits": 0 });
    let here = json!({ "kind": "here", "why": why });
    assert_eq!(follow(body.clone()).await, (Some(here), None));
    fs::remove_file(folder.join("changed")).unwrap();

    let mut next = body.clone();
    let started = ask(Ask::Start, body).await.unwrap();
    let worktree = &started["receipt"]["plan"]["request"]["worktree"];
    assert_eq!(worktree["environmentId"], "ws~asenvcfg_saved", "{started}");
    let told = &started["placeNotice"];
    assert_eq!(told["kind"], "cloud");
    assert_eq!(told["account"], "acc-test");
    assert_eq!(told["setFor"], "owner/name");
    assert_eq!(told["leftPercent"], 60);

    // New lets go of that note, so the agent's conversation has to hold it.
    let mark = root.path().canonicalize().unwrap().join("codex.silent");
    fs::write(mark, "").unwrap();
    next["idempotencyKey"] = json!("press-silent");
    next["note"] = json!("Second");
    let silent = ask(Ask::Start, next).await.unwrap();
    assert_eq!(silent["placeNotice"]["kind"], "cloud", "{silent}");
    assert_eq!(silent["receipt"]["state"], "retry_required");
    assert_eq!(silent.get("cloudRefused"), None);
    super::personal_replies::assert_words_kept(&state, &silent, "Second").await;
}

/// The phone may start a task here only when the cloud surely has nothing of
/// it, and the agent that waited for it there is ended first.
#[tokio::test]
async fn a_phone_starts_a_refused_task_here_only_with_proof() {
    use dure_hub_protocol::agent_spawn::Ask;
    use dure_phone_hub::permission::PhonePermission;
    for (script, code) in [
        (
            "echo 'You hit your usage limit' >&2; exit 1",
            Some("cloud_usage_limit"),
        ),
        ("exit 0", None),
    ] {
        let (root, mut state, _, _) = backend().await;
        let _repository = register_child_project(&state).await;
        let codex = format!(
            "#!/bin/sh\nif [ \"$1\" = --version ]; then echo codex-cli 0.179.0; exit; fi\ncat > /dev/null\n{script}\n"
        );
        install_codex_chat(&root, &mut state, &codex);
        let cloud = json!({ "worktree": { "kind": "cloud" }, "interactionPreference": null });
        let child = apply_registered_child(&state, cloud, Some("First")).await;
        let mut status = json!({ "receipt": child });
        crate::agent_start::tell_refusal(&state, &mut status).await;
        assert_eq!(
            status.get("cloudRefused"),
            code.map(|code| json!(code)).as_ref()
        );

        state.phone_hub.host(std::sync::Weak::new()).await.unwrap();
        let state = Arc::new(state);
        let start = async || {
            let here = json!({ "schemaVersion": 1, "idempotencyKey": "press-here", "note": "First",
                "providerId": "codex", "place": { "kind": "no_project" },
                "insteadOf": child.plan.request.idempotency_key });
            let paired = PhonePermission::always();
            super::phone_new_tests::ask(&state, Ask::Start, here, paired).await
        };
        let runs = async || {
            let agents = [child.plan.agent_id.as_str()];
            let found = state.store.removable_agents(&agents).await;
            !found.unwrap().is_empty()
        };
        assert!(runs().await);
        let started = start().await;
        if code.is_some() {
            let agent = started.unwrap()["receipt"]["plan"]["agentId"].clone();
            assert!(agent.is_string() && agent != child.plan.agent_id.as_str());
            assert!(!runs().await);
            // The same press again finds its agent.
            assert_eq!(start().await.unwrap()["receipt"]["plan"]["agentId"], agent);
        } else {
            assert_eq!(started.unwrap_err().code, "agent_spawn_cloud_unproven");
            assert!(runs().await);
        }
    }
}

/// A task goes to Codex Cloud once the cloud sees the project as it is here
/// and an earlier task of the project ran there with the same login.
#[tokio::test]
async fn codex_cloud_takes_a_task_only_where_it_is_known_to_work() {
    let (root, mut state, _, _) = backend().await;
    let repository = register_child_project(&state).await;
    install_codex_chat(&root, &mut state, CODEX);
    register_legacy_test_credential(&root, &state).await;
    let account = state
        .credential_profiles
        .registered_reference(&ProviderIdV1::new("codex").unwrap(), "acc-test")
        .await
        .unwrap();
    let login = json!({
        "kind": "credential_reference",
        "reference_id": account.profile().reference_id,
        "credential_generation": account.profile().credential_generation,
    });
    assert!(control_plane_capabilities().contains(&"agent_spawn.choose_place.v1".to_string()));
    let why = |reason: &str| json!({ "kind": "here", "why": { "reason": reason } });
    let folder = repository.path();

    assert_eq!(
        place(&state, "a", "opencode", &login).await,
        why("provider")
    );
    assert_eq!(place(&state, "a", "codex", &login).await, why("repository"));
    git(
        folder,
        &["remote", "add", "origin", "https://github.com/owner/name"],
    );
    let unpublished = place(&state, "a", "codex", &login).await;
    assert_eq!(unpublished["why"]["reason"], "unpublished");
    assert_eq!(unpublished["why"]["files"], 0);
    git(folder, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    let head = "refs/remotes/origin/HEAD";
    git(folder, &["symbolic-ref", head, "refs/remotes/origin/main"]);
    assert_eq!(place(&state, "a", "codex", &login).await, why("unused"));

    let child = apply_registered_child(
        &state,
        json!({"worktree": {"kind": "cloud", "environmentId": "ws~asenvcfg_saved"},
            "executionProfile": login, "interactionPreference": null}),
        Some("First"),
    )
    .await;
    let cloud = json!({ "kind": "cloud", "environmentId": "ws~asenvcfg_saved",
        "executionProfile": login });
    assert_eq!(place(&state, "a", "codex", &login).await, cloud);
    // Without a place, only the person's choice for the repository sends it.
    assert_eq!(unnamed(&state, "a", &login).await, why("not_chosen"));
    let home = state.credential_profiles.dure_home().to_path_buf();
    let choose = |clouds: &[&str]| {
        let grant = dure_provider_profile::CloudUseGrant {
            repository: "owner/name".into(),
            clouds: clouds.iter().map(ToString::to_string).collect(),
            at_ms: 1,
        };
        dure_provider_profile::allow_cloud_use(&home, grant).unwrap();
    };
    choose(&["claude"]);
    assert_eq!(unnamed(&state, "a", &login).await, why("not_chosen"));
    choose(&["claude", "codex"]);
    // Nobody sent it there, so it never risks paid usage.
    assert_eq!(unnamed(&state, "a", &login).await, why("unmeasured"));
    let read_usage = |used, minutes_ago| read_usage(&home, used, minutes_ago);
    read_usage(100.0, 0);
    assert_eq!(unnamed(&state, "a", &login).await, why("room"));
    // What was left an hour ago may be used by now.
    read_usage(40.0, 60);
    assert_eq!(unnamed(&state, "a", &login).await, why("unmeasured"));
    read_usage(40.0, 0);
    let sent = unnamed(&state, "a", &login).await;
    assert_eq!(sent["kind"], "cloud");
    assert_eq!(sent["setFor"], "owner/name");
    assert_eq!(sent["leftPercent"], 60);
    // The choice publishes nothing: a commit that isn't on GitHub stays here.
    git(folder, &["config", "user.name", "Dure QA"]);
    git(folder, &["config", "user.email", "qa@example.invalid"]);
    git(folder, &["commit", "-q", "--allow-empty", "-m", "unpushed"]);
    let unpushed = json!({ "reason": "unpublished", "files": 0, "commits": 1 });
    assert_eq!(
        unnamed(&state, "a", &login).await,
        json!({ "kind": "here", "why": unpushed })
    );
    git(folder, &["reset", "-q", "--soft", "HEAD~1"]);
    // New asks nothing where the answer is yes.
    assert_eq!(offer(&state, "codex", &login, true).await, Value::Null);
    // An agent's own worktree in the project is another checkout: what is only
    // there keeps its task here, while the project's folder is clean.
    fs::write(folder.join(".git/info/exclude"), ".worktrees/\n").unwrap();
    let own = folder.join(".worktrees/own");
    let own = own.to_str().unwrap();
    git(folder, &["worktree", "add", "-q", "-b", "own", own]);
    let from = async |path: &str| {
        let place = json!({ "kind": "current_directory", "path": path });
        let more = json!({ "onlyIfChosen": true, "place": place });
        ask_place(&state, "a", "codex", &login, more).await
    };
    assert_eq!(from(own).await["kind"], "cloud");
    git(
        Path::new(own),
        &["commit", "-q", "--allow-empty", "-m", "own"],
    );
    let here = |files: usize, commits: usize| {
        let why = json!({ "reason": "unpublished", "files": files, "commits": commits });
        json!({ "kind": "here", "why": why })
    };
    assert_eq!(from(own).await, here(0, 1));
    fs::write(Path::new(own).join("changed"), "changed").unwrap();
    assert_eq!(from(own).await, here(1, 1));
    assert_eq!(unnamed(&state, "a", &login).await["kind"], "cloud");
    git(folder, &["worktree", "remove", "--force", own]);
    dure_provider_profile::take_back_cloud_use(&home, "owner/name").unwrap();
    assert_eq!(unnamed(&state, "a", &login).await, why("not_chosen"));
    // A yes that can't be read is none, and nothing asks for it.
    let allowed = home.join("cloud-use/allowed.json");
    let kept = fs::read(&allowed).unwrap();
    fs::remove_file(home.join("cloud-use/declined.json")).unwrap();
    fs::write(&allowed, "{").unwrap();
    assert_eq!(offer(&state, "codex", &login, true).await, Value::Null);
    fs::write(&allowed, kept).unwrap();
    choose(&["codex"]);
    dure_provider_profile::take_back_cloud_use(&home, "owner/name").unwrap();
    // It was an answer, so New doesn't ask to turn it on again.
    assert_eq!(offer(&state, "codex", &login, true).await, Value::Null);
    let declined = home.join("cloud-use/declined.json");
    fs::write(&declined, "{").unwrap();
    assert_eq!(offer(&state, "codex", &login, true).await, Value::Null);
    fs::remove_file(&declined).unwrap();
    // Asked while this computer is busy, for a cloud that worked before.
    let asked = |also: bool| json!({ "repository": "owner/name", "also": also });
    assert_eq!(offer(&state, "codex", &login, true).await, asked(false));
    assert_eq!(offer(&state, "codex", &login, false).await, Value::Null);
    assert_eq!(offer(&state, "claude", &login, true).await, Value::Null);
    // A yes for another cloud is asked about without that.
    choose(&["claude"]);
    assert_eq!(offer(&state, "codex", &login, false).await, asked(true));
    // It asks only for what the cloud could take now.
    read_usage(100.0, 0);
    assert_eq!(offer(&state, "codex", &login, true).await, Value::Null);
    read_usage(40.0, 0);
    fs::write(folder.join("unpushed"), "unpushed").unwrap();
    assert_eq!(offer(&state, "codex", &login, true).await, Value::Null);
    fs::remove_file(folder.join("unpushed")).unwrap();
    let answer = dure_provider_profile::CloudUseGrant {
        repository: "owner/name".into(),
        clouds: vec!["codex".into()],
        at_ms: 1,
    };
    dure_provider_profile::decline_cloud_use(&home, answer).unwrap();
    assert_eq!(offer(&state, "codex", &login, true).await, Value::Null);
    // A start that went there keeps its place, also once that is turned off.
    let went = child.plan.request.idempotency_key.as_str();
    assert_eq!(unnamed(&state, went, &login).await, cloud);
    fs::remove_file(home.join("codex-usage-snapshots.json")).unwrap();
    // Another login's environments say nothing about this project.
    let own = json!({ "kind": "provider_default" });
    assert_eq!(place(&state, "a", "codex", &own).await, why("unused"));

    // A repeated start keeps its place, whatever changed since.
    fs::write(folder.join("changed"), "changed").unwrap();
    // It keeps the account Dure took then, also when another is selected now.
    let key = child.plan.request.idempotency_key.as_str();
    assert_eq!(place(&state, key, "codex", &login).await, cloud);
    assert_eq!(place(&state, key, "codex", &own).await, cloud);
    assert_eq!(
        place(&state, "a", "codex", &login).await,
        json!({ "kind": "here", "why": { "reason": "unpublished", "files": 1, "commits": 0 } })
    );
}

/// The person's choice for a repository is read at each start, and nothing
/// that the backend offers can turn it on.
#[tokio::test]
async fn a_start_learns_whether_the_person_chose_the_cloud_for_its_repository() {
    let (_root, state, _, _) = backend().await;
    let repository = register_child_project(&state).await;
    let choice = async || {
        let mut wire = orchestration_backend_request(&state, "choice", "", Value::Null);
        wire.operation = "agent_spawn.cloud_choice".into();
        wire.expected.required_capabilities = vec!["agent_spawn.cloud_choice.v1".into()];
        wire.body = json!({ "schemaVersion": 1,
            "place": { "kind": "project", "projectId": "child-result-project" } });
        dispatch(&state, &wire).await.unwrap()
    };
    let answer = |repository: Value, clouds: &[&str]| json!({ "schemaVersion": 1, "repository": repository, "clouds": clouds });
    assert_eq!(choice().await, answer(Value::Null, &[]));
    git(
        repository.path(),
        &["remote", "add", "origin", "git@github.com:owner/name.git"],
    );
    assert_eq!(choice().await, answer(json!("owner/name"), &[]));
    let home = state.credential_profiles.dure_home();
    let grant = dure_provider_profile::CloudUseGrant {
        repository: "Owner/Name".into(),
        clouds: vec!["codex".into()],
        at_ms: 1,
    };
    dure_provider_profile::allow_cloud_use(home, grant).unwrap();
    assert_eq!(choice().await, answer(json!("owner/name"), &["codex"]));
    dure_provider_profile::take_back_cloud_use(home, "owner/name").unwrap();
    assert_eq!(choice().await, answer(json!("owner/name"), &[]));
}
