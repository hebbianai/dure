use super::*;

const FEATURES: &str = "provider_launch_defaults.features.v1";

/// #1901: version 2 of the launch defaults carries the provider features a
/// launch turns on. A reader or writer of version 1 (an older app or CLI)
/// never sees them, and its writes keep them. Only a feature the provider
/// offers is stored.
#[test]
fn launch_features_ride_version_2_and_survive_a_version_1_writer() {
    let _fixture = process_fixture_lock();
    let temporary = tempfile::Builder::new()
        .prefix("dure-launch-features-")
        .tempdir_in("/tmp")
        .unwrap();
    fs::set_permissions(temporary.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let root = temporary.path();
    write_provider_runtime_integration_fixture(root);
    let hmux = write_session_query_fixture(root);
    assert!(
        output_with_recovery(&mut cli_command(
            root,
            &hmux,
            &["profiles", "list", "--json"],
        ))
        .status
        .success()
    );
    let descriptor = read_descriptor(root);
    let request = |operation: &str, capability: &str, body: Value| {
        backend_request(root, &descriptor, operation, &[operation, capability], body)
    };
    let put = |version: u64, key: &str, revision: u64, defaults: Value| {
        let capability = if version == 2 {
            FEATURES
        } else {
            "provider_launch_defaults.put"
        };
        request(
            "provider_launch_defaults.put",
            capability,
            json!({ "schemaVersion": version, "idempotencyKey": key,
                "expectedRevision": revision, "defaults": defaults }),
        )
    };
    let get = |version: u64| {
        let capability = if version == 2 {
            FEATURES
        } else {
            "provider_launch_defaults.get"
        };
        let response = request(
            "provider_launch_defaults.get",
            capability,
            json!({ "schemaVersion": version }),
        );
        assert_eq!(response["kind"], "dure.backend.response", "{response}");
        response["result"]["document"].clone()
    };
    let code_mode = json!({
        "permissionMode": "require_approvals",
        "features": ["experimental_code_mode"],
    });

    let turned_on = put(2, "turn-on", 0, json!({ "claude": code_mode }));
    assert_eq!(turned_on["kind"], "dure.backend.response", "{turned_on}");
    let receipt = &turned_on["result"]["receipt"];
    assert_eq!(receipt["schemaVersion"], 2);
    assert_eq!(receipt["document"]["schemaVersion"], 2);
    assert_eq!(receipt["document"]["defaults"]["claude"], code_mode);
    assert_eq!(get(2), receipt["document"]);

    let older = get(1);
    assert_eq!(older["schemaVersion"], 1);
    assert_eq!(older["revision"], 1);
    assert_eq!(
        older["defaults"],
        json!({ "claude": { "permissionMode": "require_approvals" } })
    );

    // An older writer changes the permission it knows, and the feature stays.
    let older_write = put(
        1,
        "older-writer",
        1,
        json!({ "claude": { "permissionMode": "bypass_approvals" } }),
    );
    assert_eq!(
        older_write["result"]["receipt"]["schemaVersion"], 1,
        "{older_write}"
    );
    assert_eq!(
        older_write["result"]["receipt"]["document"]["defaults"],
        json!({ "claude": { "permissionMode": "bypass_approvals" } })
    );
    assert_eq!(
        get(2)["defaults"]["claude"],
        json!({ "permissionMode": "bypass_approvals", "features": ["experimental_code_mode"] })
    );

    // Version 1 cannot carry a feature, and no provider takes one it doesn't
    // offer.
    let refused = put(1, "older-feature", 2, json!({ "claude": code_mode }));
    assert_eq!(
        refused["error"]["code"], "provider_launch_defaults_request_invalid",
        "{refused}"
    );
    let refused = put(2, "codex-code-mode", 2, json!({ "codex": code_mode }));
    assert_eq!(
        refused["error"]["code"], "provider_launch_defaults_feature_unsupported",
        "{refused}"
    );

    let turned_off = put(
        2,
        "turn-off",
        2,
        json!({ "claude": { "permissionMode": "bypass_approvals" } }),
    );
    assert_eq!(
        turned_off["result"]["receipt"]["document"]["schemaVersion"],
        1
    );
    assert_eq!(get(2), get(1));
    stop_owned_service(root, &descriptor);
}
