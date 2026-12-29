use super::*;

#[tokio::test]
async fn service_resolved_base_does_not_replace_a_changed_checkout_destination() {
    changed_worktree_input_is_not_replaced(false).await;
}

#[tokio::test]
async fn service_resolved_base_does_not_replace_a_changed_existing_branch_mode() {
    changed_worktree_input_is_not_replaced(true).await;
}

async fn changed_worktree_input_is_not_replaced(change_branch_mode: bool) {
    let root = tempfile::tempdir().unwrap();
    let store = SqliteDomainStore::open(root.path().join("domain.sqlite"))
        .await
        .unwrap();
    let providers = crate::provider_extension::test_local_agent_provider_registry();
    let mut first = dedicated_request(&"a".repeat(40), "agent/codex-1");
    if let AgentSpawnWorktreePolicyV1::Dedicated { checkout_path, .. } = &mut first.worktree {
        *checkout_path = Some(crate::fixture_programs::absolute("/repo/custom/codex-1"));
    }
    let original = preview_with_service_resolved_base(
        &store,
        &providers,
        "dure-local",
        "generation-1",
        project(),
        first.clone(),
        1,
    )
    .await
    .unwrap();
    let mut changed = first;
    if let AgentSpawnWorktreePolicyV1::Dedicated {
        base_commit_sha,
        branch_mode,
        checkout_path,
        ..
    } = &mut changed.worktree
    {
        *base_commit_sha = "b".repeat(40);
        if change_branch_mode {
            *branch_mode = dure_app::AgentSpawnBranchModeV1::Existing;
        } else {
            *checkout_path = Some(crate::fixture_programs::absolute("/repo/another/codex-1"));
        }
    }
    let result = preview_with_service_resolved_base(
        &store,
        &providers,
        "dure-local",
        "generation-2",
        project(),
        changed,
        2,
    )
    .await;
    assert_eq!(result.unwrap_err(), "agent_spawn_idempotency_conflict");
    assert_eq!(
        store
            .agent_spawn_receipt(&original.operation_id)
            .await
            .unwrap()
            .unwrap(),
        original
    );
}

#[tokio::test]
async fn a_cloud_plan_survives_reopening_and_only_an_unsupported_runtime_is_refused() {
    use crate::agent_spawn_apply::{AgentSpawnApplyBody, authorize};
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("domain.sqlite");
    let store = SqliteDomainStore::open(&path).await.unwrap();
    let providers = crate::provider_extension::test_codex_structured_agent_provider_registry();
    for cloud in [true, false] {
        let mut intent = request(if cloud { "cloud" } else { "here" });
        intent.idempotency_key = intent.agent_name.clone();
        if cloud {
            // A writer from a later release could choose an unsupported runtime.
            intent.provider_id = ProviderIdV1::new("future").unwrap();
            intent.worktree = AgentSpawnWorktreePolicyV1::Cloud {
                environment_id: Some("ws~asenvcfg_sample".into()),
            };
        }
        preview(
            &store,
            &providers,
            "dure-local",
            "generation-1",
            project(),
            intent,
            1,
        )
        .await
        .unwrap();
    }
    store.close().await;
    let store = SqliteDomainStore::open(&path).await.unwrap();
    let (runs, _) = run_page(&store, None, AgentSpawnListing::All)
        .await
        .unwrap();
    assert_eq!(runs.len(), 2);
    for run in runs {
        let result = authorize(
            &store,
            "dure-local",
            &AgentSpawnApplyBody {
                schema_version: 1,
                operation_id: run.operation_id.clone(),
                plan_token: run.plan.plan_token.clone(),
                expected_last_sequence: run.last_sequence,
                prompt: Some("private prompt".into()),
            },
        )
        .await;
        if run.plan.request.agent_name == "cloud" {
            assert_eq!(result.unwrap_err(), "cloud_runtime_unsupported");
        } else {
            assert_eq!(result.unwrap(), run);
        }
    }
}
