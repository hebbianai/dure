use super::*;
use agent_runtime_transition_apply::deferred::idle::IdleRuntime;

#[test]
fn a_larger_record_limit_does_not_expand_descriptor_or_policy_reads() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("observation.json");
    private_record::write(&path, &"a".repeat(17 * 1024)).unwrap();
    assert!(private_record::read(&path).is_err());
    assert!(
        private_record::read_bounded(&path, 32 * 1024)
            .unwrap()
            .is_some()
    );
    assert!(private_record::read_bounded(&path, 10).is_err());
    dure_backend_client::test_support::for_everyone(&path);
    assert!(private_record::read_bounded(&path, 32 * 1024).is_err());
    #[cfg(unix)]
    {
        let link = root.path().join("link.json");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert!(private_record::read_bounded(&link, 32 * 1024).is_err());
    }
}

async fn configure(
    state: &ServiceState,
    revision: u64,
    policy: Value,
) -> Result<Value, BackendDispatchError> {
    let body = serde_json::from_value(json!({
        "schemaVersion": 1, "expectedRevision": revision, "policy": policy,
    }))
    .unwrap();
    state
        .runtime_idle
        .configure(state, body)
        .await
        .map(|status| serde_json::to_value(status).unwrap())
}

async fn observe(state: &ServiceState) -> Value {
    serde_json::to_value(state.runtime_idle.observe(state).await).unwrap()
}

#[tokio::test]
async fn runtime_idle_policy_persists_across_runtime_and_generation_replacement() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    state.runtime_idle = IdleRuntime::from_value(Some("1800000"));
    let seeded = observe(&state).await;
    assert_eq!(seeded["configuration"], "enabled");
    assert_eq!(seeded["policyRevision"], 1);
    state.runtime_idle = IdleRuntime::default();
    state.descriptor.generation = random_generation().unwrap();
    make_fixture_mutation_authority(&mut state);
    assert_eq!(observe(&state).await, seeded);
    let disabled = configure(&state, 1, json!({"mode": "disabled"}))
        .await
        .unwrap();
    assert_eq!(disabled["policyRevision"], 2);
    state.runtime_idle = IdleRuntime::from_value(Some("1000"));
    assert_eq!(
        observe(&state).await,
        disabled,
        "stored opt-out overrides new launch environment"
    );
}

#[tokio::test]
async fn runtime_idle_policy_cas_and_generation_authority_protect_writes() {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let unset = observe(&state).await;
    assert_eq!(unset["policyRevision"], 0);
    assert_eq!(unset["configuration"], "enabled");
    assert_eq!(unset["afterMs"], 86_400_000, "one day where nobody chose");
    let enabled = configure(&state, 0, json!({"mode": "enabled", "afterMs": 1000}))
        .await
        .unwrap();
    assert_eq!(enabled["policyRevision"], 1);
    assert_eq!(
        configure(&state, 0, json!({"mode": "disabled"}))
            .await
            .unwrap_err()
            .code,
        "runtime_idle_policy_revision_conflict"
    );
    assert_eq!(observe(&state).await, enabled);
    let mut successor = state.descriptor.clone();
    successor.generation = random_generation().unwrap();
    successor.socket_path = generation_socket_path(root.path(), &successor.generation);
    write_descriptor(&state.canonical_descriptor_path, &successor).unwrap();
    assert_eq!(
        configure(&state, 1, json!({"mode": "disabled"}))
            .await
            .unwrap_err()
            .code,
        "runtime_idle_authority_unavailable"
    );
    assert_eq!(observe(&state).await, enabled);
    let policy = root.path().join("runtime-idle-policy-v1.json");
    fs::remove_file(&policy).unwrap();
    state.runtime_idle = IdleRuntime::from_value(Some("1000"));
    assert_eq!(observe(&state).await["afterMs"], 86_400_000);
    assert!(
        !policy.exists(),
        "a retired or staged backend cannot seed a missing policy"
    );
}

#[tokio::test]
async fn runtime_idle_policy_invalid_records_disable_without_breaking_backend() {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    state.runtime_idle = IdleRuntime::from_value(Some("1000"));
    let policy = root.path().join("runtime-idle-policy-v1.json");
    for value in [
        json!({"schemaVersion": 2, "revision": 1, "policy": {"mode": "disabled"}}),
        json!({"schemaVersion": 1, "revision": 0, "policy": {"mode": "disabled"}}),
        json!({"schemaVersion": 1, "revision": 1, "policy": {"mode": "enabled", "afterMs": 999}}),
        json!({"schemaVersion": 1, "revision": 1, "policy": {"mode": "disabled", "afterMs": 1000}}),
    ] {
        private_record::write(&policy, &value).unwrap();
        let status = observe(&state).await;
        assert_eq!(status["configuration"], "invalid");
        assert_eq!(status["afterMs"], Value::Null);
        assert_eq!(status["policyRevision"], Value::Null);
        assert!(
            configure(&state, 0, json!({"mode": "disabled"}))
                .await
                .is_err()
        );
        assert!(
            state.is_mutation_authority(),
            "bad admission policy is not backend boot failure"
        );
    }
    dure_backend_client::test_support::for_everyone(&policy);
    assert_eq!(observe(&state).await["configuration"], "invalid");
    #[cfg(unix)]
    {
        fs::remove_file(&policy).unwrap();
        std::os::unix::fs::symlink(root.path().join("absent-policy"), &policy).unwrap();
        assert_eq!(observe(&state).await["configuration"], "invalid");
        assert!(
            fs::symlink_metadata(&policy)
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }
}

#[tokio::test]
async fn runtime_idle_policy_disabled_worker_can_be_enabled_without_restart() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let state = Arc::new(state);
    let worker = tokio::spawn(agent_runtime_transition_apply::deferred::idle::run(
        Arc::clone(&state),
    ));
    tokio::task::yield_now().await;
    assert!(
        !worker.is_finished(),
        "disabled is a policy, not the end of the worker lifetime"
    );
    let first = configure(&state, 0, json!({"mode": "enabled", "afterMs": 1000}))
        .await
        .unwrap();
    assert_eq!(first["observedAtMs"], Value::Null);
    let second = configure(&state, 1, json!({"mode": "enabled", "afterMs": 1000}))
        .await
        .unwrap();
    assert_eq!(
        second["policyRevision"], 2,
        "even the same threshold starts a new policy epoch"
    );
    assert_eq!(second["observedAtMs"], Value::Null);
    worker.abort();
    assert!(worker.await.unwrap_err().is_cancelled());
}
