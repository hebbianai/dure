//! A start on an account whose folder other accounts of the computer may change.
use dure_app::ProviderIdV1;
use dure_app::ProviderRecoveryStore as _;
use dure_backend_client::test_support::grant_everyone;
use serde_json::{Value, json};

use crate::managed_structured_runtime::cloud::preflight_resume;
use crate::service_fixture::orchestration_backend_request;
use crate::workflow_tests::agent_recovery_tests::{logins_signed_in, recovery_pool_fixture};
use crate::workflow_tests::child_result_delivery_tests::register_child_project;
use crate::{BackendFailureDispositionV1, dispatch};

#[tokio::test]
async fn a_start_says_which_folder_others_may_change_and_what_to_do() {
    let (_root, state, _, _) = recovery_pool_fixture(&["work"], &[], |state, home| {
        logins_signed_in(state, home);
        false
    })
    .await;
    let _repository = register_child_project(&state).await;
    let policy = state
        .store
        .provider_recovery_policy(&ProviderIdV1::new("codex").unwrap())
        .await
        .unwrap()
        .unwrap();
    let mut wire = orchestration_backend_request(&state, "preview", "", Value::Null);
    wire.operation = "agent_spawn.preview".into();
    wire.expected.required_capabilities = vec!["agent_spawn.preview.v2".into()];
    wire.body = json!({
        "schemaVersion": 1, "idempotencyKey": "open-to-others", "projectId": "child-result-project",
        "providerId": "codex", "agentName": "demo", "worktree": {"kind": "project_root"},
        "executionProfile": policy.accounts[0].execution_profile()
    });
    let home = state.descriptor.database_path.parent().unwrap();
    let folder = home.join("accounts/codex-work");
    let icacls = |arguments: &[&str]| {
        let mut icacls = std::process::Command::new("icacls");
        let ran = icacls.arg(&folder).args(arguments).output().unwrap();
        assert!(ran.status.success(), "{ran:?}");
    };
    icacls(&["/grant", "*S-1-1-0:(OI)(CI)M"]);

    // New in the app registers the account first, the command line doesn't.
    let register = "provider_credential_profile.register";
    let mut registration = orchestration_backend_request(&state, "register", "", Value::Null);
    registration.operation = register.into();
    registration.expected.required_capabilities = vec![register.into()];
    registration.body = json!({
        "schemaVersion": 1, "providerId": "codex",
        "referenceId": policy.accounts[0].profile.reference_id, "profileDirectoryName": "codex-work"
    });
    for (request, disposition) in [
        (&registration, BackendFailureDispositionV1::RetrySame),
        (&wire, BackendFailureDispositionV1::Terminal),
    ] {
        let refused = dispatch(&state, request).await.unwrap_err();
        assert_eq!(refused.code, "credential_changeable_by_others");
        assert_eq!(
            refused.message,
            "Other accounts on this computer may change codex-work in accounts. Take their access \
             away under its Properties, Security. Check the settings there for anything you \
             didn't add, then try again."
        );
        assert_eq!(refused.disposition, disposition);
    }

    icacls(&["/remove:g", "*S-1-1-0"]);

    // A cloud Agent goes on without a launch. Only its sign-in is open here.
    let sign_in = folder.join("auth.json");
    std::fs::write(&sign_in, "sign-in").unwrap();
    grant_everyone(&sign_in, "M");
    let source = dure_app::AgentRuntimeSelectionV1 {
        schema_version: 1,
        agent_id: dure_app::AgentIdV1::new("agent-cloud").unwrap(),
        provider_id: ProviderIdV1::new("codex").unwrap(),
        interaction_profile: dure_app::AgentInteractionProfileV1::StructuredProtocol,
        execution_profile: policy.accounts[0].execution_profile(),
        permission_mode: dure_app::ProviderPermissionModeV1::Default,
        model: None,
        effort: None,
        revision: 1,
        selected_by_operation_id: None,
        updated_at_ms: 1,
    };
    let thread = Some("889433a9-049b-4b5a-af2f-8a8be49e0a34");
    let refused = preflight_resume(&state, &source, thread).await.unwrap_err();
    assert!(
        refused.message.contains("auth.json in codex-work"),
        "{refused:?}"
    );
    std::fs::remove_file(&sign_in).unwrap();

    dispatch(&state, &registration).await.unwrap();
    dispatch(&state, &wire).await.unwrap();
}
