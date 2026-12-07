use super::*;
use crate::hmux::{RecoveryExecutionKind, RecoveryExecutionRequest, RecoveryPlanRequest};
use std::fs;
use std::time::Instant;

/// #1340: an app shell is request-bound, so Hmux keeps no recipe under its
/// name. When its Host dies with the app open, the pane's restart replays the
/// shell's own launch, and the replacement can be restarted the same way.
#[test]
#[ignore = "requires its own isolated native app process and staged Hmux binaries"]
fn native_app_shell_restarts_each_time_its_host_dies() {
    let fixture = Fixture::new();
    let created = fixture.create().unwrap();
    let first = fixture.restart_after_host_loss(&created, "first-host-loss");
    let second = fixture.restart_after_host_loss(&first, "second-host-loss");
    fixture.close(&second);

    assert_eq!(first.session_name, created.session_name);
    assert_eq!(second.session_name, created.session_name);
    assert_eq!(
        fs::read_to_string(&fixture.marker).unwrap(),
        "started".repeat(3),
        "each restart replays the shell's own launch once",
    );
}

impl Fixture {
    fn restart_after_host_loss(&self, source: &SessionSummary, recovery: &str) -> SessionSummary {
        kill_host_and_wait_until_stale(source);
        let plan = self
            .manager
            .plan_recovery(RecoveryPlanRequest {
                session_id: source.session_id.clone(),
                workspace_id: source.workspace_id.clone(),
                expected_source_fence: None,
                conversation_id: None,
                adapter_supports_explicit_resume: false,
                confirmed: false,
            })
            .unwrap();
        // The fixture's launch runs a command, so a restart asks first; a shell
        // without any launch to replay is refused as having no recipe.
        assert_eq!(
            (plan.reason, plan.requires_confirmation),
            (Some("update_requires_confirmation"), true),
            "plan: {plan:?}",
        );
        let request = RecoveryExecutionRequest {
            recovery_id: format!("standalone_rehost_{recovery}"),
            kind: RecoveryExecutionKind::PlainShell,
            session_id: source.session_id.clone(),
            workspace_id: source.workspace_id.clone(),
            expected_source_fence: None,
            require_socket_owner_absent: false,
            expected_target_build_id: None,
            conversation_id: None,
            adapter_supports_explicit_resume: false,
            confirmed: true,
            managed_launch: None,
        };
        // The shell may outlive its Host briefly; that refusal is retryable.
        let deadline = Instant::now() + Duration::from_secs(10);
        let receipt = loop {
            match self
                .manager
                .execute_recovery(self.app.handle(), request.clone())
            {
                Ok(receipt) => break receipt,
                Err(error)
                    if error.starts_with("hmux_recovery_source_process_live")
                        && Instant::now() < deadline =>
                {
                    std::thread::sleep(Duration::from_millis(100));
                }
                Err(error) => panic!("recovery failed: {error}"),
            }
        };
        assert_eq!(receipt.outcome, "restored", "receipt: {receipt:?}");
        let replacement = receipt.replacement_session.unwrap();
        assert_ne!(replacement.session_id, source.session_id);
        assert_eq!(replacement.workspace_id, source.workspace_id);
        let catalog = product_catalog().unwrap();
        let descriptor = catalog
            .find(&SessionSelector::new(
                &replacement.session_id,
                Some(replacement.workspace_id.clone()),
            ))
            .unwrap();
        assert_eq!(
            probe_local_session_exact(&catalog, &descriptor),
            SessionProbeStatus::Healthy
        );
        replacement
    }
}

fn kill_host_and_wait_until_stale(session: &SessionSummary) {
    let catalog = product_catalog().unwrap();
    let selector = SessionSelector::new(&session.session_id, Some(session.workspace_id.clone()));
    let descriptor = catalog.find(&selector).unwrap();
    let host = libc::pid_t::try_from(descriptor.host_process.process_id).unwrap();
    // SAFETY: the pid names the Host this fixture's isolated app just started.
    assert_eq!(unsafe { libc::kill(host, libc::SIGKILL) }, 0);
    let deadline = Instant::now() + Duration::from_secs(10);
    while probe_local_session_exact(&catalog, &descriptor) == SessionProbeStatus::Healthy {
        assert!(Instant::now() < deadline, "the killed Host still answers");
        std::thread::sleep(Duration::from_millis(50));
    }
}
