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
    let mut wire = orchestration_backend_request(state, key, "", Value::Null);
    wire.operation = "agent_spawn.choose_place".into();
    wire.expected.required_capabilities = vec!["agent_spawn.choose_place.v1".into()];
    wire.body = json!({
        "schemaVersion": 1,
        "idempotencyKey": key,
        "providerId": provider,
        "executionProfile": login,
        "accountFixed": false,
        "place": { "kind": "project", "projectId": "child-result-project" },
    });
    dispatch(state, &wire).await.unwrap()["destination"].clone()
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
