use super::*;

const CAPABILITY: &str = "agent_spawn.host_check.v1";

/// Plans a Codex Run with `permission` and asks this host about it.
async fn checked(state: &ServiceState, permission: &str) -> (Value, Value) {
    let repository = crate::workspace_git::tests::repository().await;
    register_project(
        &state.projects_catalog_path,
        "host-check-project".into(),
        "Host check fixture".into(),
        repository
            .path()
            .canonicalize()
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
        state,
        &authority,
        &json!({
            "schemaVersion": 1,
            "idempotencyKey": "host-check",
            "projectId": "host-check-project",
            "providerId": "codex",
            "agentName": "worker",
            "worktree": { "kind": "project_root" },
            "promptDigest": null,
            "permissionOverride": permission,
        }),
    )
    .await
    .unwrap();
    let operation_id = preview["receipt"]["operationId"].clone();
    let answer = check(state, &operation_id).await.unwrap();
    (operation_id, answer)
}

async fn check(state: &ServiceState, operation_id: &Value) -> Result<Value, BackendDispatchError> {
    let mut wire = orchestration_backend_request(state, "host-check", "", Value::Null);
    wire.operation = "agent_spawn.host_check".into();
    wire.expected.required_capabilities = vec![CAPABILITY.into()];
    wire.body = json!({ "schemaVersion": 1, "operationId": operation_id });
    dispatch(state, &wire).await
}

/// The check reads the planned Run by its operation and is advertised; a Run
/// it doesn't know is refused.
#[tokio::test]
async fn the_host_check_answers_for_a_planned_run_over_the_backend_wire() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    assert!(control_plane_capabilities().contains(&CAPABILITY.to_string()));
    // Codex runs without its sandbox here, so whether this host has one
    // doesn't matter.
    let (operation_id, answer) = checked(&state, "bypass_approvals").await;
    assert_eq!(
        answer,
        json!({ "schemaVersion": 1, "operationId": operation_id, "warnings": [] })
    );
    assert_eq!(
        check(&state, &json!("spawn-unknown"))
            .await
            .unwrap_err()
            .code,
        "agent_spawn_request_invalid"
    );
}

/// An agent another agent or a script orders starts without Code Mode where
/// its account has not agreed to it (#4452), and whoever orders it hears so. A
/// person's own Run is asked instead.
#[tokio::test]
async fn an_unattended_order_hears_that_its_account_has_not_agreed_to_code_mode() {
    assert!(control_plane_capabilities().contains(&"agent_spawn.unattended.v1".to_string()));
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    state.agent_providers = Arc::new(provider_extension::test_bundled_provider_registry(
        "claude",
        root.path().join("codex-fixture").to_str().unwrap(),
        false,
    ));
    let folder = root.path().join("accounts/claude-test");
    fs::create_dir_all(&folder).unwrap();
    for directory in [folder.parent().unwrap(), &folder] {
        fs::set_permissions(directory, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let registration = provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
        schema_version: PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
        provider_id: "claude".into(),
        reference_id: "account".into(),
        profile_directory_name: "claude-test".into(),
    };
    let profile = state
        .credential_profiles
        .register(registration)
        .await
        .unwrap();
    let account = json!({
        "kind": "credential_reference",
        "reference_id": profile.reference_id,
        "credential_generation": profile.credential_generation,
    });
    let _repository = super::child_result_delivery_tests::register_child_project(&state).await;
    let authority = BackendRequestAuthority {
        backend_id: state.descriptor.backend_id.clone(),
        generation: state.descriptor.generation.clone(),
    };
    let mut plan = 0;
    let mut warned = async |parent: Value, unattended: bool| {
        plan += 1;
        let preview = preview_agent_spawn(
            &state,
            &authority,
            &json!({
                "schemaVersion": 1,
                "idempotencyKey": format!("code-mode-{plan}"),
                "projectId": "child-result-project",
                "providerId": "claude",
                "agentName": format!("worker-{plan}"),
                "worktree": { "kind": "project_root" },
                "promptDigest": null,
                "interactionPreference": "native_cli",
                "executionProfile": account.clone(),
                "parentAgent": parent,
            }),
        )
        .await
        .unwrap();
        let mut body = json!({
            "schemaVersion": 1,
            "operationId": preview["receipt"]["operationId"],
        });
        if unattended {
            body["unattended"] = json!(true);
        }
        let answer = crate::agent_spawn_host_check::read(&state, &body).await;
        answer.unwrap()["warnings"].clone()
    };
    let lead = json!({"agentId":"agent-lead"});
    let not_agreed = json!([{ "code": "code_mode_not_agreed" }]);

    // Nothing turns Code Mode on yet.
    assert_eq!(warned(lead.clone(), false).await, json!([]));
    let mut claude = ProviderLaunchDefaultV1::new(ProviderLaunchPermissionModeV1::RequireApprovals);
    let code_mode = dure_app::ProviderLaunchFeatureIdV1::new("experimental_code_mode").unwrap();
    claude.features.insert(code_mode);
    state
        .store
        .put_provider_launch_defaults(
            &ProviderLaunchDefaultsPutRequestV1 {
                schema_version: dure_app::PROVIDER_LAUNCH_DEFAULTS_SCHEMA_VERSION_V2,
                idempotency_key: "code-mode".into(),
                expected_revision: 0,
                defaults: BTreeMap::from([(ProviderIdV1::new("claude").unwrap(), claude)]),
            },
            1,
        )
        .await
        .unwrap();
    assert_eq!(warned(lead.clone(), false).await, not_agreed);
    assert_eq!(warned(Value::Null, false).await, json!([]));
    assert_eq!(warned(Value::Null, true).await, not_agreed);
    fs::write(
        folder.join(".claude.json"),
        r#"{"codeModeCaveatsAcceptedV1":true,"codeModeAutoModeCaveatAcceptedV1":true}"#,
    )
    .unwrap();
    assert_eq!(warned(lead, false).await, json!([]));
    assert_eq!(warned(Value::Null, true).await, json!([]));
}

/// On Linux with a real Codex on PATH: set `DURE_LIVE_CODEX_SANDBOX` to
/// `available`, or to the cause `codex sandbox -- true` shows there.
#[tokio::test]
#[ignore = "requires Linux with Codex installed"]
async fn live_codex_sandbox() {
    let expected = match std::env::var("DURE_LIVE_CODEX_SANDBOX").unwrap().as_str() {
        "available" => json!([]),
        cause => json!([{ "code": "codex_sandbox_unavailable", "cause": cause }]),
    };
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let (_, answer) = checked(&state, "require_approvals").await;
    assert_eq!(answer["warnings"], expected);
}
