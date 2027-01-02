use super::*;
use crate::workflow_tests::child_result_delivery_tests::{
    apply_registered_child, register_child_project,
};
use dure_app::AgentSpawnJournalStore as _;

#[path = "kept_place_tests.rs"]
mod kept;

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

fn publish_main(folder: &Path) {
    git(folder, &["branch", "-M", "main"]);
    git(folder, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    let head = "refs/remotes/origin/HEAD";
    git(folder, &["symbolic-ref", head, "refs/remotes/origin/main"]);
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
    publish_main(folder);
    let earlier = json!({ "worktree": { "kind": "cloud", "environmentId": "ws~asenvcfg_saved" },
        "executionProfile": login, "interactionPreference": null });
    apply_registered_child(&state, earlier, Some("First")).await;
    let home = state.credential_profiles.dure_home().to_path_buf();
    read_usage(&home, 40.0, 0);
    let state = Arc::new(state);
    let ask = async |kind, body| {
        super::phone_new_tests::ask(&state, kind, body, PhonePermission::always()).await
    };
    let chosen = async || {
        let projects = vec![("child-result-project".to_owned(), folder.to_path_buf())];
        crate::agent_start::chosen_projects(&state, &provider, projects).await
    };
    assert!(chosen().await.is_empty());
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
    assert_eq!(chosen().await, ["child-result-project"]);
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

    let mut private = body.clone();
    private["note"] = json!("First\n/home/lunarbird/work");
    let why = json!({"reason":"cloud_task_private","kind":"home_path","line":2});
    assert_eq!(
        follow(private).await,
        (Some(json!({"kind":"here","why":why})), None)
    );

    // Git knows at the first look that the repository has the path, and can't
    // tell at the second. The start goes by the first.
    fs::write(folder.join("paths"), "/home/lunarbird/work").unwrap();
    git(folder, &["add", "paths"]);
    git(folder, &["commit", "-qm", "paths"]);
    publish_main(folder);
    let mut known = body.clone();
    known["idempotencyKey"] = json!("press-known");
    known["note"] = json!("Read /home/lunarbird/work");
    let place = crate::agent_start::follow_choice(&state, &mut known).await;
    assert_eq!(place.unwrap()["kind"], "cloud");
    git(folder, &["symbolic-ref", "-d", "refs/remotes/origin/HEAD"]);
    let authority = BackendRequestAuthority {
        backend_id: state.descriptor.backend_id.clone(),
        generation: state.descriptor.generation.clone(),
    };
    let phone = crate::agent_start::Source::Phone;
    let sent = crate::agent_start::start(&state, &authority, phone, &known).await;
    assert_eq!(sent.unwrap()["receipt"]["state"], "succeeded");
    let mut unseen = known.clone();
    unseen["idempotencyKey"] = json!("press-unseen");
    unseen["note"] = json!("List /home/lunarbird/work");
    let phone = crate::agent_start::Source::Phone;
    let refused = crate::agent_start::start(&state, &authority, phone, &unseen).await;
    assert_eq!(refused.unwrap_err().code, "cloud_task_private");
    publish_main(folder);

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

/// Codex Cloud needs a published checkout and a prior run with the same login.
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
    publish_main(folder);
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
    let current = place(&state, "current", "codex", &login).await;
    assert_eq!(current["kind"], "cloud");
    // The choice publishes nothing: a commit that isn't on GitHub stays here.
    git(folder, &["config", "user.name", "Dure QA"]);
    git(folder, &["config", "user.email", "qa@example.invalid"]);
    git(folder, &["commit", "-q", "--allow-empty", "-m", "unpushed"]);
    let unpushed = json!({ "reason": "unpublished", "files": 0, "commits": 1 });
    assert_eq!(
        unnamed(&state, "a", &login).await,
        json!({ "kind": "here", "why": unpushed })
    );
    git(folder, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    git(folder, &["reset", "-q", "--soft", "HEAD~1"]);
    assert_eq!(place(&state, "behind", "codex", &login).await, current);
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
    // A worktree for the task then starts from that commit.
    let own_commit = kept::head(Path::new(own));
    let here = |files: usize, commits: usize| {
        let why = json!({ "reason": "unpublished", "files": files, "commits": commits,
            "baseCommitSha": own_commit });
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

#[tokio::test]
async fn private_cloud_note_never_reaches_the_plan_chat_or_provider() {
    let (root, mut state, _, _) = backend().await;
    let repository = register_child_project(&state).await;
    publish_main(repository.path());
    let script = CODEX.replace("cat > /dev/null", "touch \"$0.called\"\ncat > /dev/null");
    install_codex_chat(&root, &mut state, &script);
    let key = "fada1234-1234-4123-8123-123456789abc";
    let note = "lunarbird-marker@moonbird.dev";
    let mut wire = orchestration_backend_request(&state, "private", "", Value::Null);
    wire.operation = "agent_spawn.start".into();
    wire.expected.required_capabilities = vec!["agent_spawn.cloud.v1".into()];
    wire.body = json!({"schemaVersion":1,"idempotencyKey":key,"note":note,
        "providerId":"codex","worktree":{"kind":"cloud"},
        "place":{"kind":"project","projectId":"child-result-project"}});
    let names = state.store.occupied_agent_names().await.unwrap();
    let worktrees = || {
        std::process::Command::new("git")
            .args(["worktree", "list", "--porcelain"])
            .current_dir(repository.path())
            .output()
            .unwrap()
            .stdout
    };
    let before = worktrees();
    let failure = dispatch(&state, &wire).await.unwrap_err();
    let recent = crate::workflow_tests::kept_notice_tests::recent(&state).await;
    assert_eq!(
        recent["items"].as_array().unwrap().len(),
        0,
        "no chat after refusal"
    );
    assert_eq!(failure.code, "cloud_task_private");
    assert_eq!(
        failure.details,
        Some(json!({"findings":[{"line":1,"kind":"email"}]}))
    );
    assert!(!format!("{failure:?}").contains("lunarbird"));
    assert!(!root.path().join("codex.called").exists());
    assert!(
        state
            .store
            .agent_spawn_receipt_by_idempotency_key(key)
            .await
            .unwrap()
            .is_none()
    );
    fn no_trace(path: &Path) {
        for entry in fs::read_dir(path).unwrap() {
            let entry = entry.unwrap();
            let ty = entry.file_type().unwrap();
            if ty.is_dir() {
                no_trace(&entry.path());
            } else if ty.is_file() {
                assert!(
                    !fs::read(entry.path())
                        .unwrap()
                        .windows(9)
                        .any(|w| w == b"lunarbird")
                );
            }
        }
    }
    assert_eq!(names, state.store.occupied_agent_names().await.unwrap());
    assert!(!before.is_empty());
    assert_eq!(before, worktrees());
    no_trace(root.path());
    wire.body["idempotencyKey"] = json!("clean");
    wire.body["note"] = json!("check formatting");
    let started = dispatch(&state, &wire).await.unwrap();
    assert_eq!(started["receipt"]["state"], "succeeded");
    assert!(root.path().join("codex.called").exists());
}

#[tokio::test]
async fn private_cloud_override_needs_the_person_and_the_same_text() {
    let (root, mut state, _, _) = backend().await;
    let _repository = register_child_project(&state).await;
    install_codex_chat(&root, &mut state, CODEX);
    let note = "connect to windmill.lan";
    let mut wire = orchestration_backend_request(&state, "confirmed", "", Value::Null);
    wire.operation = "agent_spawn.start".into();
    wire.expected.required_capabilities = vec![
        "agent_spawn.start.v1".into(),
        "agent_spawn.cloud_task_private.v1".into(),
    ];
    wire.body = json!({"schemaVersion":1,"idempotencyKey":"fbad1234-1234-4123-8123-123456789abc",
        "note":note,"confirmedPromptDigest":dure_app::AgentSpawnPromptDigestV1::sha256(note),
        "providerId":"codex","worktree":{"kind":"cloud"},
        "place":{"kind":"project","projectId":"child-result-project"}});
    assert_eq!(
        dispatch(&state, &wire).await.unwrap_err().code,
        "cloud_task_private"
    );
    wire.input_origin = Some(dure_app::AgentInputOriginV1::Person);
    wire.expected
        .required_capabilities
        .push(dure_app::AGENT_PERSON_INPUT_CAPABILITY_V1.into());
    wire.body["note"] = json!("connect to windmill.lan too");
    assert_eq!(
        dispatch(&state, &wire).await.unwrap_err().code,
        "cloud_task_private"
    );
    wire.body["note"] = json!(note);
    wire.body["startedByAgent"] = json!(true);
    wire.expected
        .required_capabilities
        .push("agent_spawn.started_by_agent.v1".into());
    assert_eq!(
        dispatch(&state, &wire).await.unwrap_err().code,
        "cloud_task_private"
    );
    wire.body.as_object_mut().unwrap().remove("startedByAgent");
    let result = dispatch(&state, &wire).await.unwrap();
    assert_eq!(result["receipt"]["state"], "succeeded");
    assert!(
        result["receipt"]["plan"]["request"]
            .get("confirmedPromptDigest")
            .is_none()
    );
}

#[tokio::test]
async fn private_cloud_apply_discards_before_any_step_on_every_route() {
    use crate::folder_questions::{FolderHold, UntrustedFolder};
    use crate::start_attendance::Attendance;
    let (root, mut state, _, _) = backend().await;
    let _repository = register_child_project(&state).await;
    install_codex_chat(&root, &mut state, CODEX);
    let auth = BackendRequestAuthority {
        backend_id: state.descriptor.backend_id.clone(),
        generation: state.descriptor.generation.clone(),
    };
    for (key, folder, cause, attendance) in [
        (
            "cli",
            UntrustedFolder::Ask,
            dure_app::AgentStartCauseV1::Request,
            Attendance::Recorded,
        ),
        (
            "schedule",
            UntrustedFolder::Decided(FolderHold::Nowhere),
            dure_app::AgentStartCauseV1::Schedule,
            Attendance::Recorded,
        ),
        (
            "workflow",
            UntrustedFolder::Launch,
            dure_app::AgentStartCauseV1::Request,
            Attendance::Nobody,
        ),
        (
            "folder",
            UntrustedFolder::AskFromStart,
            dure_app::AgentStartCauseV1::Request,
            Attendance::Recorded,
        ),
    ] {
        let note = "Go to 192.168.2.12";
        let plan = preview_agent_spawn(
            &state,
            &auth,
            &json!({
                "schemaVersion":1,"idempotencyKey":key,"projectId":"child-result-project",
                "providerId":"codex","agentName":key,"worktree":{"kind":"cloud"},
                "promptDigest":dure_app::AgentSpawnPromptDigestV1::sha256(note)
            }),
        )
        .await
        .unwrap();
        let receipt: dure_app::AgentSpawnJournalReceiptV1 =
            serde_json::from_value(plan["receipt"].clone()).unwrap();
        let apply = agent_spawn_apply::AgentSpawnApplyBody {
            schema_version: 1,
            operation_id: receipt.operation_id.clone(),
            plan_token: receipt.plan.plan_token,
            expected_last_sequence: receipt.last_sequence,
            prompt: Some(note.into()),
        };
        let error = apply_agent_spawn_in(&state, &auth, apply, folder, cause, attendance, None)
            .await
            .unwrap_err();
        assert_eq!(error.code, "cloud_task_private", "{key}");
        let ended = state
            .store
            .agent_spawn_receipt(&receipt.operation_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(ended.state, dure_app::AgentSpawnJournalStateV1::Failed);
        assert!(ended.completed.is_empty());
        assert!(!agent_start::note_exists(&state, &ended).await.unwrap());
    }
}

#[tokio::test]
async fn private_cloud_login_in_a_saved_choice_starts_in_a_local_worktree() {
    let (root, state, launcher, _) = backend().await;
    let repository = register_child_project(&state).await;
    git(
        repository.path(),
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/moonlight/starlight",
        ],
    );
    publish_main(repository.path());
    register_legacy_test_credential(&root, &state).await;
    state
        .store
        .rename_provider_account(
            &ProviderIdV1::new("codex").unwrap(),
            "acc-test",
            &dure_app::ProviderAccountNameInputV1::new("Moonlight").unwrap(),
        )
        .await
        .unwrap();
    dure_provider_profile::allow_cloud_use(
        state.credential_profiles.dure_home(),
        dure_provider_profile::CloudUseGrant {
            repository: "moonlight/starlight".into(),
            clouds: vec!["codex".into()],
            at_ms: 1,
        },
    )
    .unwrap();
    let mut body = json!({"schemaVersion":1,"idempotencyKey":"press-local","providerId":"codex",
        "place":{"kind":"project","projectId":"child-result-project"},"cloudIfChosen":true,
        "interactionPreference":"native_cli","note":"Use Moonlight"});
    let place = agent_start::follow_choice(&state, &mut body).await.unwrap();
    assert_eq!(
        place,
        json!({"kind":"here","why":{"reason":"cloud_task_private","line":1,"kind":"login"}})
    );
    let authority = BackendRequestAuthority {
        backend_id: state.descriptor.backend_id.clone(),
        generation: state.descriptor.generation.clone(),
    };
    let result = agent_start::start(&state, &authority, agent_start::Source::Phone, &body)
        .await
        .unwrap();
    assert_eq!(
        result["receipt"]["plan"]["request"]["worktree"]["kind"],
        "dedicated"
    );
    assert_eq!(launcher.requests().len(), 1);
}

#[tokio::test]
async fn private_cloud_choice_is_capability_gated_and_does_not_write_the_task() {
    let (_root, state, _, _) = backend().await;
    let _repo = register_child_project(&state).await;
    let mut wire = orchestration_backend_request(&state, "read-only", "", Value::Null);
    wire.operation = "agent_spawn.choose_place".into();
    wire.expected.required_capabilities = vec!["agent_spawn.choose_place.v1".into()];
    wire.body = place_body("read-only", "codex", &json!({"kind":"provider_default"}));
    wire.body["note"] = json!("See /Users/lunarbird/secret");
    assert_eq!(
        dispatch(&state, &wire).await.unwrap_err().code,
        "backend_capability_required"
    );
    wire.expected
        .required_capabilities
        .push("agent_spawn.cloud_task_private.v1".into());
    let refusal = dispatch(&state, &wire).await.unwrap_err();
    assert_eq!(refusal.code, "cloud_task_private");
    assert!(!format!("{refusal:?}").contains("lunarbird"));
    assert!(
        state
            .store
            .agent_spawn_receipt_by_idempotency_key("read-only")
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn work_teammate_answer_checks_only_the_text_without_starting_anything() {
    let (_root, state, launcher, _) = backend().await;
    let key = "work-teammate-answer";
    let mut wire = orchestration_backend_request(&state, key, "", Value::Null);
    wire.operation = "agent_spawn.choose_place".into();
    wire.expected.required_capabilities = vec![
        "agent_spawn.choose_place.v1".into(),
        "agent_spawn.cloud_task_private.v1".into(),
    ];
    wire.body = place_body(key, "work", &json!({"kind":"provider_default"}));
    wire.body["checkOnly"] = json!(true);
    wire.body["onlyIfChosen"] = json!(false);
    wire.body["place"] = json!({"kind":"no_project"});
    wire.body["note"] = json!("Next step\nTry sky+test@bird.dev\nConnect to windmill.lan");
    let refusal = dispatch(&state, &wire).await.unwrap_err();
    assert_eq!(refusal.code, "cloud_task_private");
    assert_eq!(
        refusal.details,
        Some(json!({"findings":[{"kind":"email","line":2},{"kind":"private_host","line":3}]}))
    );
    assert!(!format!("{refusal:?}").contains("bird.dev"));
    wire.body["note"] = json!("Next step\nSee notes.txt");
    assert_eq!(
        dispatch(&state, &wire).await.unwrap(),
        json!({"schemaVersion":1})
    );
    assert!(launcher.requests().is_empty());
    assert!(
        state
            .store
            .agent_spawn_receipt_by_idempotency_key(key)
            .await
            .unwrap()
            .is_none()
    );
}

/// The answer leaves the computer for a person, not for a cloud that has the
/// repository: what stands there is named all the same.
#[tokio::test]
async fn work_teammate_answer_follows_the_projects_rules_and_skips_nothing_published() {
    let (_root, state, launcher, _) = backend().await;
    let repository = register_child_project(&state).await;
    let folder = repository.path();
    let note = "Next step\nTry sky+test@bird.dev\nAsk about Lunar Heron";
    fs::write(folder.join("notes"), note).unwrap();
    git(folder, &["add", "notes"]);
    git(folder, &["commit", "-qm", "notes"]);
    publish_main(folder);
    let rule = json!({ "schemaVersion": 1, "projectId": "child-result-project", "action": {
        "kind": "add_pattern", "name": "code-name", "patternKind": "literal", "pattern": "Lunar Heron" } });
    let peer = crate::project_redaction::CallerPeer::from_socket(None);
    crate::project_redaction::update(&state, &rule, peer)
        .await
        .unwrap();
    let registered = fs::read(&state.projects_catalog_path).unwrap();
    let key = "work-teammate-answer";
    let check = async |provider: &str, place: Value, note: &str| {
        let mut body = place_body(key, provider, &json!({"kind":"provider_default"}));
        body["checkOnly"] = json!(true);
        body["onlyIfChosen"] = json!(false);
        body["place"] = place;
        body["note"] = json!(note);
        crate::agent_start::choose_place(&state, &body).await
    };
    let project = json!({ "kind": "folder", "path": folder });
    let clean = json!({ "schemaVersion": 1 });

    let refusal = check("work", project.clone(), note).await.unwrap_err();
    assert_eq!(refusal.code, "cloud_task_private");
    assert_eq!(
        refusal.details,
        Some(json!({"findings":[{"kind":"email","line":2},{"kind":"project_rule","line":3}]}))
    );
    assert!(!format!("{refusal:?}").contains("Heron"));
    let elsewhere = tempfile::tempdir().unwrap();
    let unregistered = json!({ "kind": "folder", "path": elsewhere.path() });
    for place in [project.clone(), unregistered] {
        assert_eq!(check("work", place, "See notes.txt").await.unwrap(), clean);
    }
    assert!(state.cloud_tasks.is_empty());

    // A cloud start still skips the published address, and is kept.
    let published = "Try sky+test@bird.dev";
    let cloud = check("codex", project.clone(), published).await;
    assert_eq!(cloud.unwrap(), clean);
    assert!(!state.cloud_tasks.is_empty());
    state.cloud_tasks.forget();

    let id = dure_app::ProjectIdV1::new("child-result-project").unwrap();
    let profile = dure_provider_profile::project_redaction_path(&state.home, &id);
    fs::write(&profile, b"{broken").unwrap();
    let unreadable = check("work", project, note).await.unwrap_err();
    assert_eq!(
        unreadable.code,
        dure_app::PROJECT_REDACTION_UNREADABLE_CODE_V1
    );
    assert!(unreadable.details.is_none());

    assert!(state.cloud_tasks.is_empty());
    assert_eq!(fs::read(&state.projects_catalog_path).unwrap(), registered);
    assert!(launcher.requests().is_empty());
    let started = state.store.agent_spawn_receipt_by_idempotency_key(key);
    assert!(started.await.unwrap().is_none());
}

/// The task went out and its answer got lost. Sent again, the start must not
/// say that nothing was sent; before its task went out, it is still checked.
#[tokio::test]
async fn a_cloud_start_sent_again_is_refused_only_before_its_task_went_out() {
    let (root, mut state, _, _) = backend().await;
    let repository = register_child_project(&state).await;
    let folder = repository.path();
    fs::write(folder.join("hosts"), "windmill.lan").unwrap();
    git(folder, &["add", "hosts"]);
    git(folder, &["commit", "-qm", "hosts"]);
    publish_main(folder);
    install_codex_chat(
        &root,
        &mut state,
        "#!/bin/sh\nif [ \"$1\" = --version ]; then echo codex-cli 0.179.0; exit; fi\ncat > /dev/null\necho sent >> \"$0.sent\"\n",
    );
    let authority = BackendRequestAuthority {
        backend_id: state.descriptor.backend_id.clone(),
        generation: state.descriptor.generation.clone(),
    };
    let body = json!({ "schemaVersion": 1, "idempotencyKey": "sent-again",
        "note": "Connect to windmill.lan", "providerId": "codex",
        "worktree": { "kind": "cloud" },
        "place": { "kind": "project", "projectId": "child-result-project" } });
    let start = async || {
        let source = crate::agent_start::Source::DesktopOrCli;
        crate::agent_start::start(&state, &authority, source, &body).await
    };
    let first = start().await.unwrap();
    assert_eq!(first["receipt"]["state"], "retry_required", "{first}");
    // From now on the same text has a finding.
    git(folder, &["symbolic-ref", "-d", "refs/remotes/origin/HEAD"]);
    state.cloud_tasks.forget();
    start().await.unwrap();
    let count = root.path().canonicalize().unwrap().join("codex.sent");
    assert_eq!(fs::read_to_string(&count).unwrap(), "sent\n");

    // The launch alone sends nothing: the conversation has no such message yet.
    let options = sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path());
    let pool = sqlx::SqlitePool::connect_with(options).await.unwrap();
    sqlx::query("DELETE FROM agent_turn_effects")
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
    assert_eq!(start().await.unwrap_err().code, "cloud_task_private");
    assert_eq!(fs::read_to_string(&count).unwrap(), "sent\n");
}
