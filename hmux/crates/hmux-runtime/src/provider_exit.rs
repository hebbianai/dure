//! After reap, a failed finalization step cannot undo the provider's exit.

use hmux_host::local_discovery::{ExitedManifest, LifetimeLock, SessionDiscovery};
use hmux_host::local_protocol::{Exit, ProcessProof, ScreenSnapshot, SessionFence};
use hmux_host::provider_epoch::{ExitTombstone, ProviderExitStatus};
use hmux_host::session_host::SessionHost;

pub(crate) fn fault_for_test(code: &str) -> bool {
    cfg!(debug_assertions)
        && std::env::var("HMUX_RUNTIME_TEST_EXIT_FAULT").is_ok_and(|fault| fault == code)
}

/// Keep raw errors (which can contain paths or provider data) out of both logs.
pub(crate) struct Finalization<F>(pub(crate) F);

impl<F: Fn(&'static str)> Finalization<F> {
    pub(crate) fn degraded(&self, code: &'static str) {
        (self.0)(code);
    }

    pub(crate) fn step<T, E>(&self, code: &'static str, result: Result<T, E>) -> Option<T> {
        match result {
            Ok(value) if !fault_for_test(code) => Some(value),
            _ => {
                self.degraded(code);
                None
            }
        }
    }

    /// SessionHost normally builds the tombstone with its full snapshot.
    /// Even without a snapshot we still know the exact generation and status.
    pub(crate) fn complete(
        &self,
        host: Option<&mut SessionHost>,
        fence: SessionFence,
        provider_process: ProcessProof,
        status: ProviderExitStatus,
    ) -> (ExitTombstone, Option<ScreenSnapshot>) {
        let mut final_output_seq = 0;
        if let Some(host) = host {
            final_output_seq = host.current_output_seq();
            if let Some(completed) = self.step(
                "complete_provider",
                host.complete_provider(&fence, status.clone()),
            ) {
                return (completed.tombstone, Some(completed.final_snapshot));
            }
        }
        let tombstone = ExitTombstone {
            fence,
            provider_process,
            provider_conversation_identity: None,
            exit: Exit {
                final_output_seq,
                exit_code: status.exit_code,
                platform_status: status.platform_status,
                reason: status.reason,
            },
            exit_kind: status.kind,
            created_unix_ms: status.created_unix_ms,
            failure: status.failure,
        };
        (tombstone, None)
    }

    pub(crate) fn publish(
        &self,
        discovery: &SessionDiscovery,
        lock: &LifetimeLock,
        manifest: ExitedManifest,
    ) -> crate::Result<()> {
        // publish_exited reads back the current generation and accepts an
        // identical record if the first attempt failed after the rename.
        let permanent = fault_for_test("exit_manifest_permanent");
        if !permanent
            && !fault_for_test("exit_manifest_retry")
            && discovery.publish_exited(lock, manifest.clone()).is_ok()
        {
            return Ok(());
        }
        self.degraded("exit_manifest_retry");
        std::thread::sleep(std::time::Duration::from_millis(100));
        if permanent || discovery.publish_exited(lock, manifest).is_err() {
            self.degraded("exit_manifest_failed");
            return Err("exit_manifest_failed".into());
        }
        Ok(())
    }

    pub(crate) fn retire(&self, discovery: &SessionDiscovery, lock: &LifetimeLock) {
        if let Some(manifest) = self.step("retirement_manifest", discovery.read_manifest()) {
            if fault_for_test("retire_exited")
                || discovery
                    .retire_exited_current(lock, &manifest.generation())
                    .is_err()
            {
                self.degraded("retire_exited");
            }
        }
    }
}
