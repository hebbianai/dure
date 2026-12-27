//! After reap, a failed finalization step cannot undo the provider's exit.

use hmux_host::local_discovery::{
    DiscoveryManifest, ExitedManifest, LifetimeLock, SessionDiscovery,
};
use hmux_host::local_protocol::{Exit, ProcessProof, SessionFence};
use hmux_host::provider_epoch::{ExitTombstone, ProviderExitStatus};

#[cfg(debug_assertions)]
pub(crate) fn fault_for_test(code: &str) -> bool {
    std::env::var("HMUX_RUNTIME_TEST_EXIT_FAULT").is_ok_and(|fault| fault == code)
}

/// Keep raw errors (which can contain paths or provider data) out of both logs.
pub(crate) fn step<T, E>(code: &'static str, result: Result<T, E>) -> Result<T, &'static str> {
    #[cfg(debug_assertions)]
    if fault_for_test(code) {
        return Err(code);
    }
    result.map_err(|_| code)
}

/// Even without a final snapshot we know the exact generation and status.
pub(crate) fn fallback(
    fence: SessionFence,
    provider_process: ProcessProof,
    status: ProviderExitStatus,
    final_output_seq: u64,
) -> ExitTombstone {
    ExitTombstone {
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
    }
}

pub(crate) struct Finalization<F>(pub(crate) F);

impl<F: Fn(&'static str)> Finalization<F> {
    pub(crate) fn degraded(&self, code: &'static str) {
        (self.0)(code);
    }

    pub(crate) fn best_effort<T, E>(&self, code: &'static str, result: Result<T, E>) -> Option<T> {
        step(code, result)
            .inspect_err(|code| self.degraded(code))
            .ok()
    }

    pub(crate) fn publish(
        &self,
        discovery: &SessionDiscovery,
        lock: &LifetimeLock,
        mut manifest: ExitedManifest,
    ) -> crate::Result<()> {
        // Configure can leave the in-memory policy quarantined. Read the durable
        // policy on each attempt, keeping all generation checks in publish_exited.
        // After a post-rename error, retry the identical Exited record.
        for attempt in 0..2 {
            if attempt == 1 {
                self.degraded("exit_manifest_retry");
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            #[cfg(debug_assertions)]
            if fault_for_test("exit_manifest_permanent")
                || (attempt == 0 && fault_for_test("exit_manifest_retry"))
            {
                continue;
            }
            match discovery.read_manifest() {
                Ok(DiscoveryManifest::Ready(ready)) => {
                    manifest.common.retirement_policy = ready.common.retirement_policy;
                }
                Ok(_) => {}
                Err(_) => continue,
            }
            if discovery.publish_exited(lock, manifest.clone()).is_ok() {
                return Ok(());
            }
        }
        self.degraded("exit_manifest_failed");
        Err("exit_manifest_failed".into())
    }

    pub(crate) fn retire(&self, discovery: &SessionDiscovery, lock: &LifetimeLock) {
        if let Some(manifest) = self.best_effort("retirement_manifest", discovery.read_manifest()) {
            #[cfg(debug_assertions)]
            if fault_for_test("retire_exited") {
                return self.degraded("retire_exited");
            }
            if discovery
                .retire_exited_current(lock, &manifest.generation())
                .is_err()
            {
                self.degraded("retire_exited");
            }
        }
    }
}
