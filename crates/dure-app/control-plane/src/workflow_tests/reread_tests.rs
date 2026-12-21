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
    fs::set_permissions(&unsafe_catalog, fs::Permissions::from_mode(0o666)).unwrap();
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

/// Commits a new selection and binding on another account during the next
/// read of the Agent, between its selection and binding reads, on top of
/// whatever was committed before.
fn commit_selection_during_next_read(state: &ServiceState, agent_id: &AgentIdV1) {
    let store = Arc::clone(&state.store);
    let owned = agent_id.clone();
    seam::change_during_next_read(agent_id.as_str(), move || async move {
        let source = store
            .agent_runtime_selection(&owned)
            .await
            .unwrap()
            .unwrap();
        let binding = store
            .agent_interaction_for_agent(&owned)
            .await
            .unwrap()
            .unwrap();
        commit_intervening_selection(&store, &source, &binding, true).await;
    });
}

/// A Chat Agent of its own, so no other test reads it while a change waits.
async fn chat_agent(
    state: &ServiceState,
    name: &str,
) -> (AgentRuntimeSelectionV1, AgentInteractionBindingV1) {
    let agent_id = AgentIdV1::new(name).unwrap();
    let provider_id = ProviderIdV1::new("provider.codex").unwrap();
    state
        .store
        .upsert_agent(&AgentRecordV1 {
            agent_id: agent_id.clone(),
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            provider_id: provider_id.clone(),
            display_name: name.into(),
            created_at_ms: 2,
            updated_at_ms: 2,
        })
        .await
        .unwrap();
    initialize_structured_source_for_provider(state, agent_id, provider_id).await
}

#[tokio::test]
async fn a_binding_committed_while_inspect_read_it_is_read_once_more() {
    // The desktop asks for the projection, the CLI for the plain inspection.
    for (shape, operation) in [
        ("desktop", "agent_runtime.projection.inspect"),
        ("cli", "agent_runtime.inspect"),
    ] {
        let (_root, state, launcher, _) = fixture(Vec::new()).await;
        let (source, _) = chat_agent(&state, &format!("reread-inspect-{shape}")).await;
        let subject = source.agent_id.as_str();
        let inspect = wire(
            &state,
            "reread-inspect",
            operation,
            &[operation],
            json!({ "schemaVersion": 1, "agentId": subject }),
        );
        let before = dispatch(&state, &inspect).await.unwrap();
        assert_eq!(seam::reads(subject), 1, "{shape}");

        commit_selection_during_next_read(&state, &source.agent_id);
        let raced = dispatch(&state, &inspect).await.unwrap();
        assert_eq!(seam::reads(subject), 3, "{shape}");
        assert_ne!(raced, before, "{shape}: the read after the commit");
        assert_eq!(dispatch(&state, &inspect).await.unwrap(), raced, "{shape}");
        assert_eq!(seam::reads(subject), 4, "{shape}");

        // Committed again during each of the two reads: refused without a
        // third read, although a third would have found them agreeing.
        commit_selection_during_next_read(&state, &source.agent_id);
        commit_selection_during_next_read(&state, &source.agent_id);
        assert_eq!(
            dispatch(&state, &inspect).await.unwrap_err().code,
            "agent_runtime_observation_authority_stale",
            "{shape}"
        );
        assert_eq!(seam::reads(subject), 6, "{shape}");
        let settled = dispatch(&state, &inspect).await.unwrap();
        assert_ne!(settled, raced, "{shape}");
        assert_eq!(seam::reads(subject), 7, "{shape}");
        assert!(launcher.requests().is_empty());
    }
}

fn transition_wire(
    state: &ServiceState,
    attempt: &str,
    source: &AgentRuntimeSelectionV1,
    expected_source_revision: Option<i64>,
) -> BackendRequest {
    wire(
        state,
        attempt,
        "agent_runtime.transition",
        &["agent_runtime.transition"],
        serde_json::to_value(
            agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
                schema_version: 1,
                agent_id: source.agent_id.clone(),
                target_interaction_profile: source.interaction_profile,
                expected_source_revision,
                expected_operation_id: None,
                source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
                only_if_ended: false,
                share_conversations: false,
                target_execution_profile: None,
                target_launch_selection: None,
                target_provider_id: None,
            },
        )
        .unwrap(),
    )
}

async fn request_receipt(state: &ServiceState, attempt: &str) -> Option<Value> {
    let key = agent_runtime_transition_apply::runtime_transition_identity(attempt)
        .unwrap()
        .1;
    state
        .store
        .agent_runtime_request_receipt(&key)
        .await
        .unwrap()
        .map(|receipt| serde_json::to_value(receipt).unwrap())
}

#[tokio::test]
async fn a_fresh_transition_goes_on_from_a_binding_committed_during_its_first_read() {
    let (_root, state, launcher, _) = fixture(Vec::new()).await;
    let (source, _) = chat_agent(&state, "reread-transition").await;
    let subject = source.agent_id.as_str();
    // A stable request reads the Agent for its decision and again for its
    // answer; the commit during the first read adds exactly one read.
    dispatch(
        &state,
        &transition_wire(&state, "reread-stable", &source, None),
    )
    .await
    .unwrap();
    let stable_reads = seam::reads(subject);
    commit_selection_during_next_read(&state, &source.agent_id);
    let request = transition_wire(&state, "reread-transition", &source, None);
    let receipt = dispatch(&state, &request).await.unwrap();
    assert_eq!(seam::reads(subject), stable_reads * 2 + 1);
    // The request continued from the second read: the selection the commit
    // made is the one it found already selected, and it records one result.
    let current = state
        .store
        .agent_runtime_selection(&source.agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(current.revision, 2);
    let recorded = request_receipt(&state, "reread-transition").await.unwrap();
    assert_eq!(
        recorded["outcome"]["selection"]["revision"], 2,
        "{recorded}"
    );
    assert!(
        state
            .store
            .active_agent_runtime_transition(&source.agent_id)
            .await
            .unwrap()
            .is_none()
    );
    assert!(launcher.requests().is_empty());
    // Its replay answers the same without reading the Agent again for a new
    // decision.
    assert_eq!(dispatch(&state, &request).await.unwrap(), receipt);
}

#[tokio::test]
async fn a_fresh_transition_never_applies_its_expected_revision_to_a_newer_selection() {
    let (_root, state, launcher, _) = fixture(Vec::new()).await;
    let (source, _) = chat_agent(&state, "reread-expected").await;
    let subject = source.agent_id.as_str();
    // The account changed between the two reads; the request named revision 1.
    commit_selection_during_next_read(&state, &source.agent_id);
    let failure = dispatch(
        &state,
        &transition_wire(&state, "reread-expected", &source, Some(1)),
    )
    .await
    .unwrap_err();
    assert_eq!(failure.code, "agent_runtime_transition_conflict");
    assert_eq!(seam::reads(subject), 2);
    assert_eq!(request_receipt(&state, "reread-expected").await, None);
    assert!(
        state
            .store
            .active_agent_runtime_transition(&source.agent_id)
            .await
            .unwrap()
            .is_none()
    );
    assert!(launcher.requests().is_empty());

    // Changed during both reads: refused after two reads with nothing
    // recorded, although a third read would have found them agreeing.
    commit_selection_during_next_read(&state, &source.agent_id);
    commit_selection_during_next_read(&state, &source.agent_id);
    let twice = dispatch(
        &state,
        &transition_wire(&state, "reread-twice", &source, None),
    )
    .await
    .unwrap_err();
    assert_eq!(twice.code, "agent_runtime_observation_authority_stale");
    assert_eq!(seam::reads(subject), 4);
    assert_eq!(request_receipt(&state, "reread-twice").await, None);
    assert!(
        state
            .store
            .active_agent_runtime_transition(&source.agent_id)
            .await
            .unwrap()
            .is_none()
    );
    dispatch(
        &state,
        &transition_wire(&state, "reread-settled", &source, None),
    )
    .await
    .unwrap();
    assert_eq!(
        request_receipt(&state, "reread-settled").await.unwrap()["outcome"]["selection"]["revision"],
        4
    );
    assert!(launcher.requests().is_empty());
}
