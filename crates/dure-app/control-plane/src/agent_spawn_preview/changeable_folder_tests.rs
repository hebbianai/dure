//! A start on an account whose folder other accounts of the computer may change.
use dure_app::ProviderIdV1;
use dure_app::ProviderRecoveryStore as _;
use serde_json::{Value, json};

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
             away under its Properties, Security, then try again."
        );
        assert_eq!(refused.disposition, disposition);
    }

    // A turn in the cloud starts Codex on the account without a launch.
    let codex = ProviderIdV1::new("codex").unwrap();
    let refused = state
        .credential_profiles
        .resolve_bound_to_start(&codex, &policy.accounts[0].execution_profile())
        .await
        .unwrap_err();
    let sentence = refused.changeable_by_others().unwrap();
    assert!(sentence.contains("codex-work in accounts"), "{sentence}");

    icacls(&["/remove:g", "*S-1-1-0"]);
    dispatch(&state, &registration).await.unwrap();
    dispatch(&state, &wire).await.unwrap();
}
