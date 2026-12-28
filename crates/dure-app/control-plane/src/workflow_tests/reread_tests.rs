//! A read that saw its subject change while it looked is read once more, in
//! the same handler, before the request's first effect (#2909). Every request
//! here goes through the shared dispatch entry with the shapes the desktop and
//! the CLI send; the seam changes the subject between the two looks of a read
//! and counts the reads that got that far.

use super::runtime_transition_noop_tests::commit_intervening_selection;
use super::*;
use crate::reread::seam;
use dure_app::AgentSpawnJournalStore;

const PROJECT_ID: &str = "reread-project";

fn wire(
    state: &ServiceState,
    request_id: &str,
    operation: &str,
    capabilities: &[&str],
    body: Value,
) -> BackendRequest {
    let mut request = orchestration_backend_request(state, request_id, "", Value::Null);
    request.operation = operation.into();
    request.expected.required_capabilities = capabilities
        .iter()
        .map(|capability| capability.to_string())
        .collect();
    request.body = body;
    request
}

fn canonical(repository: &TempDir) -> String {
    repository
        .path()
        .canonicalize()
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

async fn register(state: &ServiceState) -> TempDir {
    let repository = crate::workspace_git::tests::repository().await;
    register_project(
        &state.projects_catalog_path,
        PROJECT_ID.into(),
        "Reread fixture".into(),
        canonical(&repository),
    )
    .unwrap();
    repository
}

fn catalog_subject(state: &ServiceState) -> String {
    state.projects_catalog_path.to_str().unwrap().to_string()
}

/// Rewrites the catalog with the same content during its next read, as a
/// registration of another project replaces the file.
fn rewrite_catalog_during_next_read(state: &ServiceState) {
    let path = state.projects_catalog_path.clone();
    seam::change_during_next_read(&catalog_subject(state), move || async move {
        let copy = path.with_extension("rewritten");
        fs::copy(&path, &copy).unwrap();
        fs::rename(&copy, &path).unwrap();
    });
}

/// Puts `replacement` at the catalog's path during its next read.
fn replace_catalog_during_next_read(state: &ServiceState, replacement: PathBuf) {
    let path = state.projects_catalog_path.clone();
    seam::change_during_next_read(&catalog_subject(state), move || async move {
        fs::rename(&replacement, &path).unwrap();
    });
}

#[tokio::test]
async fn a_catalog_replaced_while_a_projects_request_read_it_is_read_once_more() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let repository = register(&state).await;
    let subject = catalog_subject(&state);
    // The project list the desktop and the CLI ask for, the CLI's show, and
    // the folder resolve the CLI asks before a Run.
    let requests = [
        wire(
            &state,
            "reread-list",
            "projects.list",
            &["projects.list"],
            json!({ "schemaVersion": 1, "maxItems": 128 }),
        ),
        wire(
            &state,
            "reread-show",
            "projects.show",
            &["projects.show"],
            json!({ "schemaVersion": 1, "projectId": PROJECT_ID }),
        ),
        wire(
            &state,
            "reread-resolve",
            "projects.resolve",
            &["projects.resolve"],
            json!({ "schemaVersion": 1, "path": canonical(&repository) }),
        ),
    ];
    for request in &requests {
        let operation = &request.operation;
        let reads = seam::reads(&subject);
        let stable = dispatch(&state, request).await.unwrap();
        assert_eq!(seam::reads(&subject), reads + 1, "{operation}");
        assert!(stable.to_string().contains(PROJECT_ID), "{stable}");

        rewrite_catalog_during_next_read(&state);
        assert_eq!(
            dispatch(&state, request).await.unwrap(),
            stable,
            "{operation}"
        );
        assert_eq!(seam::reads(&subject), reads + 3, "{operation}");

        // Changed again during the second read: no third read.
        rewrite_catalog_during_next_read(&state);
        rewrite_catalog_during_next_read(&state);
        let failure = dispatch(&state, request).await.unwrap_err();
        assert_eq!(
            failure.code, "backend_projects_catalog_changed",
            "{operation}"
        );
        assert_eq!(seam::reads(&subject), reads + 5, "{operation}");
    }
}

/// The preview body the desktop sends (`src/lib/ipc/dureAgentRun.ts`).
fn desktop_preview(key: &str) -> Value {
    json!({
        "schemaVersion": 1,
        "idempotencyKey": key,
        "projectId": PROJECT_ID,
        "providerId": "codex",
        "executionProfile": { "kind": "provider_default" },
        "agentName": key,
        "worktree": { "kind": "project_root" },
        "providerConversationRef": null,
        "promptDigest": null,
        "interactionPreference": "native_cli",
    })
}

/// The preview body `dure run` sends for a folder (`cli/lib/agent-spawn-query.mjs`).
fn cli_preview(key: &str, project_path: &str) -> Value {
    json!({
        "schemaVersion": 1,
        "idempotencyKey": key,
        "projectPath": project_path,
        "providerId": "codex",
        "agentName": key,
        "interactionPreference": "native_cli",
        "worktree": { "kind": "project_root" },
        "promptDigest": null,
    })
}

fn preview_wire(state: &ServiceState, body: Value) -> BackendRequest {
    wire(
        state,
        "reread-preview",
        "agent_spawn.preview",
        &["agent_spawn.preview.v2"],
        body,
    )
}

fn apply_wire(state: &ServiceState, receipt: &Value) -> BackendRequest {
    wire(
        state,
        "reread-apply",
        "agent_spawn.apply",
        &["agent_spawn.apply"],
        json!({
            "schemaVersion": 1,
            "operationId": receipt["operationId"],
            "planToken": receipt["plan"]["planToken"],
            "expectedLastSequence": receipt["lastSequence"],
        }),
    )
}

async fn recorded(state: &ServiceState, receipt: &Value) -> dure_app::AgentSpawnJournalReceiptV1 {
    let operation_id = OperationIdV1::new(receipt["operationId"].as_str().unwrap()).unwrap();
    state
        .store
        .agent_spawn_receipt(&operation_id)
        .await
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn a_spawn_planned_and_started_over_a_replaced_catalog_starts_once() {
    let (_root, state, launcher, _) =
        fixture(vec![LaunchOutcome::Succeed, LaunchOutcome::Succeed]).await;
    let repository = register(&state).await;
    let subject = catalog_subject(&state);
    for (shape, body) in [
        ("desktop", desktop_preview("reread-desktop")),
        ("cli", cli_preview("reread-cli", &canonical(&repository))),
    ] {
        let launches = launcher.requests().len();
        let reads = seam::reads(&subject);
        rewrite_catalog_during_next_read(&state);
        let preview = dispatch(&state, &preview_wire(&state, body)).await.unwrap();
        assert_eq!(seam::reads(&subject), reads + 2, "{shape}");
        let planned = &preview["receipt"];
        assert_eq!(planned["lastSequence"], 1, "{shape}: {preview}");
        assert_eq!(planned["plan"]["request"]["projectId"], PROJECT_ID);

        // Only the plan is recorded: the apply reads a replaced catalog once
        // more and starts the same plan once.
        rewrite_catalog_during_next_read(&state);
        let apply = apply_wire(&state, planned);
        let applied = dispatch(&state, &apply).await.unwrap();
        assert_eq!(
            applied["receipt"]["state"], "succeeded",
            "{shape}: {applied}"
        );
        assert_eq!(seam::reads(&subject), reads + 4, "{shape}");
        assert_eq!(launcher.requests().len(), launches + 1, "{shape}");
        assert_eq!(
            applied["receipt"]["plan"], planned["plan"],
            "{shape}: the plan is the one previewed"
        );

        // The same apply again, as after a lost reply: the committed receipt,
        // no catalog read and no second start.
        assert_eq!(dispatch(&state, &apply).await.unwrap(), applied, "{shape}");
        assert_eq!(seam::reads(&subject), reads + 4, "{shape}");
        assert_eq!(launcher.requests().len(), launches + 1, "{shape}");
    }
}

#[tokio::test]
async fn a_replaced_catalog_never_retargets_a_planned_spawn() {
    let (root, state, launcher, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    let _repository = register(&state).await;
    let subject = catalog_subject(&state);

    // The project now names another root: the plan's root and repository no
    // longer match, so nothing starts and the plan stays as it was.
    let preview = dispatch(
        &state,
        &preview_wire(&state, desktop_preview("reread-root")),
    )
    .await
    .unwrap();
    let other = crate::workspace_git::tests::repository().await;
    let swapped = root.path().join("swapped-projects.json");
    register_project(
        &swapped,
        PROJECT_ID.into(),
        "Reread fixture".into(),
        canonical(&other),
    )
    .unwrap();
    replace_catalog_during_next_read(&state, swapped);
    let reads = seam::reads(&subject);
    let failure = dispatch(&state, &apply_wire(&state, &preview["receipt"]))
        .await
        .unwrap_err();
    assert_eq!(failure.code, "agent_spawn_project_authority_changed");
    assert_eq!(seam::reads(&subject), reads + 2);
    assert!(launcher.requests().is_empty());
    assert_eq!(recorded(&state, &preview["receipt"]).await.last_sequence, 1);

    // A replacement anyone may write is refused on the second read, before
    // any plan exists.
    let unsafe_catalog = root.path().join("unsafe-projects.json");
    fs::copy(&state.projects_catalog_path, &unsafe_catalog).unwrap();
    #[cfg(unix)]
    fs::set_permissions(&unsafe_catalog, fs::Permissions::from_mode(0o666)).unwrap();
    #[cfg(windows)]
    dure_backend_client::test_support::for_everyone(&unsafe_catalog);
    replace_catalog_during_next_read(&state, unsafe_catalog);
    let failure = dispatch(
        &state,
        &preview_wire(&state, desktop_preview("reread-unsafe")),
    )
    .await
    .unwrap_err();
    assert_eq!(failure.code, "backend_projects_catalog_unsafe");
    let status = dispatch(
        &state,
        &wire(
            &state,
            "reread-status",
            "agent_spawn.status",
            &["agent_spawn.status"],
            json!({ "schemaVersion": 1, "idempotencyKey": "reread-unsafe" }),
        ),
    )
    .await
    .unwrap();
    assert_eq!(status["receipt"], Value::Null, "{status}");
    assert!(launcher.requests().is_empty());
}

#[tokio::test]
async fn a_spawn_past_its_plan_keeps_its_single_catalog_read() {
    let (_root, state, launcher, _) = fixture(vec![
        LaunchOutcome::Fail("fixture_retryable_launch_failed"),
        LaunchOutcome::Succeed,
    ])
    .await;
    let _repository = register(&state).await;
    let subject = catalog_subject(&state);
    let preview = dispatch(
        &state,
        &preview_wire(&state, desktop_preview("reread-later")),
    )
    .await
    .unwrap();
    let _ = dispatch(&state, &apply_wire(&state, &preview["receipt"])).await;
    assert_eq!(launcher.requests().len(), 1);
    let failed = serde_json::to_value(recorded(&state, &preview["receipt"]).await).unwrap();
    assert!(failed["lastSequence"].as_u64().unwrap() > 1, "{failed}");

    // A stage already ran: the same replacement ends the retry with the
    // read's own refusal after one read, and nothing starts again.
    rewrite_catalog_during_next_read(&state);
    let reads = seam::reads(&subject);
    let retry = apply_wire(&state, &failed);
    let failure = dispatch(&state, &retry).await.unwrap_err();
    assert_eq!(failure.code, "backend_projects_catalog_changed");
    assert_eq!(seam::reads(&subject), reads + 1);
    assert_eq!(launcher.requests().len(), 1);
    assert_eq!(
        serde_json::to_value(recorded(&state, &preview["receipt"]).await).unwrap(),
        failed
    );

    // A request for another backend generation is refused before it is
    // admitted: no read and no start.
    let mut stale = retry.clone();
    stale.expected.generation = "another-generation".into();
    assert_eq!(
        dispatch(&state, &stale).await.unwrap_err().code,
        "backend_expectation_mismatch"
    );
    assert_eq!(seam::reads(&subject), reads + 1);
    assert_eq!(launcher.requests().len(), 1);

    let applied = dispatch(&state, &retry).await.unwrap();
    assert_eq!(applied["receipt"]["state"], "succeeded", "{applied}");
    assert_eq!(launcher.requests().len(), 2);
}

#[tokio::test]
async fn a_prepared_first_stage_keeps_its_single_catalog_read() {
    let (_root, state, launcher, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    let _repository = register(&state).await;
    let subject = catalog_subject(&state);
    let preview = dispatch(
        &state,
        &preview_wire(&state, desktop_preview("reread-prepared")),
    )
    .await
    .unwrap();
    let planned = recorded(&state, &preview["receipt"]).await;
    let plan = &planned.plan;
    // The first stage was prepared and its reply lost: nothing completed,
    // yet the journal is past its plan, so the plan alone no longer proves
    // that nothing ran.
    let prepared = state
        .store
        .append_agent_spawn_event(&dure_app::AgentSpawnJournalEventV1 {
            event_id: dure_app::OperationEventIdV1::new("reread-prepared-worktree").unwrap(),
            operation_id: plan.operation_id.clone(),
            sequence: 2,
            plan_token: plan.plan_token.clone(),
            body: dure_app::AgentSpawnJournalEventBodyV1::StagePrepared {
                attempt: 1,
                inputs: dure_app::AgentSpawnStageInputsV1::Worktree {
                    workspace_id: plan.workspace_id.clone(),
                    project_root_id: plan.authority.root_id.clone(),
                    repository_id: plan.authority.repository_id.clone(),
                    policy: plan.request.worktree.clone(),
                },
            },
            recorded_at_ms: planned.updated_at_ms,
        })
        .await
        .unwrap();
    assert!(prepared.completed.is_empty());
    assert_eq!(prepared.last_sequence, 2);

    rewrite_catalog_during_next_read(&state);
    let reads = seam::reads(&subject);
    let failure = dispatch(
        &state,
        &apply_wire(&state, &serde_json::to_value(&prepared).unwrap()),
    )
    .await
    .unwrap_err();
    assert_eq!(failure.code, "backend_projects_catalog_changed");
    assert_eq!(seam::reads(&subject), reads + 1);
    assert!(launcher.requests().is_empty());
    assert_eq!(recorded(&state, &preview["receipt"]).await, prepared);
}

/// A single-read caller (`agent_runtime_projection::read_from`, used by child
/// listing and other single-read paths) always observes a coherent commit even
/// while concurrent commits switch accounts and replace bindings (#2946).
#[tokio::test]
async fn single_read_runtime_projection_never_splits_selection_and_binding_across_commits() {
    let (_root, state, _launcher, _) = fixture(Vec::new()).await;
    let agent_id = AgentIdV1::new("reread-single-tx").unwrap();
    let provider_id = ProviderIdV1::new("provider.codex").unwrap();
    state
        .store
        .upsert_agent(&AgentRecordV1 {
            agent_id: agent_id.clone(),
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            provider_id: provider_id.clone(),
            display_name: "SingleTx".into(),
            created_at_ms: 2,
            updated_at_ms: 2,
        })
        .await
        .unwrap();
    let (mut selection, mut binding) =
        initialize_structured_source_for_provider(&state, agent_id.clone(), provider_id).await;

    let writer_store = Arc::clone(&state.store);
    let writer_agent = agent_id.clone();
    let writer = tokio::spawn(async move {
        for _ in 0..24 {
            commit_intervening_selection(&writer_store, &selection, &binding, true).await;
            selection = writer_store
                .agent_runtime_selection(&writer_agent)
                .await
                .unwrap()
                .unwrap();
            binding = writer_store
                .agent_interaction_for_agent(&writer_agent)
                .await
                .unwrap()
                .unwrap();
        }
    });

    let mut observed_revisions = Vec::new();
    while !writer.is_finished() {
        match crate::agent_runtime_projection::read_from(&state.store, &agent_id).await {
            Ok(crate::agent_runtime_projection::AgentRuntimeObservedV1::Stable {
                selection,
                authority,
            }) => {
                authority
                    .validate_for_selection(&selection)
                    .expect("single-transaction read must return matching selection and binding");
                observed_revisions.push(selection.revision);
            }
            Ok(crate::agent_runtime_projection::AgentRuntimeObservedV1::Transitioning {
                ..
            }) => {}
            other => panic!(
                "expected coherent stable or transitioning observation, got {}",
                other.err().unwrap_or_else(|| "unexpected state".into())
            ),
        }
        tokio::task::yield_now().await;
    }
    writer.await.unwrap();
    let final_observed = crate::agent_runtime_projection::read_from(&state.store, &agent_id)
        .await
        .expect("final read succeeds");
    let crate::agent_runtime_projection::AgentRuntimeObservedV1::Stable {
        selection,
        authority,
    } = final_observed
    else {
        panic!("expected final stable observation");
    };
    authority.validate_for_selection(&selection).unwrap();
    assert!(selection.revision > 1, "{observed_revisions:?}");
}
