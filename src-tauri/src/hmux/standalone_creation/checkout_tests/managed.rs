use super::*;

mod advance;
mod exact_resume;
mod recovery;
mod replacement_recovery;
mod retirement_recovery;

fn with_stop_fault<T>(checkpoint: &str, operation: impl FnOnce() -> T) -> T {
    struct Restore(Option<std::ffi::OsString>);
    impl Drop for Restore {
        fn drop(&mut self) {
            match self.0.take() {
                Some(value) => std::env::set_var("HMUX_TEST_MANAGED_STOP_FAULT", value),
                None => std::env::remove_var("HMUX_TEST_MANAGED_STOP_FAULT"),
            }
        }
    }
    // Only the serial, disposable native fixture may set this broker fault.
    let _restore = Restore(std::env::var_os("HMUX_TEST_MANAGED_STOP_FAULT"));
    std::env::set_var("HMUX_TEST_MANAGED_STOP_FAULT", checkpoint);
    operation()
}

fn launch(fixture: &Fixture, identity: &str) -> crate::hmux::ManagedCreateLaunch {
    crate::hmux::ManagedCreateLaunch {
        replace_current: false,
        account_moved: false,
        idempotency_key: format!("create-{identity}"),
        session_id: format!("session-{identity}"),
        workspace_id: "managed-checkout-workspace".into(),
        provider_id: "test-provider".into(),
        conversation_id: None,
        permission_mode: hmux_client::PermissionMode::Default,
        credential_id: None,
        credential_generation: None,
        provider_state_environment: Default::default(),
        cwd: fixture.checkout.to_string_lossy().into_owned(),
        command: format!(
            "/bin/sh -c {}",
            crate::shell_words::quote(&format!(
                "printf started >> {}; exec sleep 60",
                crate::shell_words::quote(fixture.marker.to_str().unwrap()),
            )),
        ),
        initial_prompt: None,
        rows: 24,
        columns: 80,
        terminal_environment: Default::default(),
        terminal_default_colors: Default::default(),
    }
}

fn create_current(
    fixture: &Fixture,
    request: crate::hmux::ManagedCreateLaunch,
) -> crate::hmux::ManagedCreateSummary {
    fixture
        .manager
        .create_current_managed(fixture.app.handle(), request)
        .unwrap()
}

fn close(fixture: &Fixture, created: &crate::hmux::ManagedCreateSummary) {
    fixture
        .manager
        .stop_managed_create_chain_v2(
            fixture.app.handle(),
            &created.idempotency_key,
            &created.session.session_id,
            &created.session.workspace_id,
        )
        .unwrap();
}

#[test]
#[ignore = "requires isolated native app roots and staged Hmux binaries"]
fn native_managed_provider_create_retains_checkout_until_logical_close() {
    let fixture = Fixture::new();
    let created = create_current(&fixture, launch(&fixture, "owned"));
    let claims = read_git_checkout_claims(&fixture.registration).unwrap();
    let removal = fixture.removal("managed-provider-live");
    let admission = removal.admit().and_then(|permit| permit.abort());
    let catalog = product_catalog().unwrap();
    let descriptor = catalog
        .find(&SessionSelector::new(
            &created.session.session_id,
            Some(created.session.workspace_id.clone()),
        ))
        .unwrap();
    let health = probe_local_session_exact(&catalog, &descriptor);
    // Observe the missing protection without deleting a live provider's cwd.
    close(&fixture, &created);
    assert_eq!(
        claims.len(),
        1,
        "the desktop managed provider bypassed checkout ownership"
    );
    assert_eq!(admission.unwrap_err().code, "checkout_use_in_use");
    assert_eq!(health, SessionProbeStatus::Healthy);
    assert!(read_git_checkout_claims(&fixture.registration)
        .unwrap()
        .is_empty());
    fixture
        .removal("managed-provider-finished")
        .admit()
        .unwrap()
        .remove()
        .unwrap();
    assert!(!fixture.checkout.exists());
}

#[test]
#[ignore = "requires isolated native app roots and staged Hmux binaries"]
fn native_managed_provider_replay_shares_one_claim_and_cannot_reopen_closed() {
    let mut fixture = Fixture::new();
    let created = create_current(&fixture, launch(&fixture, "replayed"));
    drop(std::mem::take(&mut fixture.manager));
    let replayed = create_current(&fixture, launch(&fixture, "replayed"));
    let claims = read_git_checkout_claims(&fixture.registration).unwrap();
    close(&fixture, &replayed);
    let after_close = advance::advance(&fixture, "replayed", false);
    let reopened = advance::receipt(&after_close);
    if let Some(reopened) = reopened {
        close(&fixture, reopened);
    }
    assert_eq!(created.outcome, "created");
    assert_eq!(replayed.outcome, "reused");
    assert_eq!(replayed.session.stop_fence, created.session.stop_fence);
    assert_eq!(claims.len(), 1);
    assert!(
        reopened.is_none(),
        "logical close cannot be reopened by a create retry: {after_close:?}"
    );
    assert!(read_git_checkout_claims(&fixture.registration)
        .unwrap()
        .is_empty());
}
