use crate::connection::{ConnectionOptions, LocalAttachRole};
use crate::error::host_refused;
use crate::{ClientError, LocalSession, LocalSessionCatalog, SessionClass, SessionSelector};
use hmux_session_protocol::{
    AGENT_RUNTIME_STATE_CAPABILITY, AgentRuntimeLifecycle, DismissLimitMenu,
    DismissLimitMenuRefusal, DismissLimitMenuState, FrameBody, LIMIT_MENU_DISMISS_CAPABILITY,
    MANAGED_AUTHORIZATION_GRANT_CAPABILITY, SCREEN_SNAPSHOT_PROFILE_CAPABILITY,
    ScreenSnapshotProfile, SessionFence,
};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Outcome of asking a managed Host to press bare Escape to close a running
/// provider's usage-limit menu.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LimitMenuDismissOutcome {
    /// The Host wrote bare Escape and the published projection cleared
    /// `limit_menu_open`.
    Closed,
    /// The Host wrote bare Escape, and the close wait elapsed before the
    /// program redrew without the limit menu.
    EscapeWritten,
    /// The Host refused before writing any byte to the PTY.
    Refused(DismissLimitMenuRefusal),
    /// The Host predates `limit_menu_dismiss_v1` and was not asked.
    Unsupported,
}

/// Asks one exact local managed generation to press bare Escape to close its
/// usage-limit menu after the caller verified the limit has reset.
pub fn dismiss_local_limit_menu(
    catalog: &LocalSessionCatalog,
    expected: &SessionFence,
    timeout: Duration,
    close_wait: Duration,
) -> Result<LimitMenuDismissOutcome, ClientError> {
    let session = catalog.open(&SessionSelector::new(
        &expected.session_id,
        Some(expected.workspace_id.clone()),
    ))?;
    if session.descriptor().session_class != SessionClass::Managed {
        return Err(ClientError::transport(
            "hmux_limit_menu_dismiss_requires_managed",
            "limit menu dismiss requires a managed session",
        ));
    }
    if !session.descriptor().matches_fence(expected) {
        return Err(ClientError::transport(
            "hmux_expected_generation_mismatch",
            "managed session generation changed before limit menu dismiss",
        ));
    }
    session.dismiss_limit_menu(timeout, close_wait)
}

impl LocalSession {
    /// Asks a managed Host to press bare Escape to close a running provider's
    /// usage-limit menu, then waits up to `close_wait` for `limit_menu_open`
    /// to clear on the published projection. Returns `Unsupported` for Hosts
    /// that predate `limit_menu_dismiss_v1`.
    pub fn dismiss_limit_menu(
        &self,
        timeout: Duration,
        close_wait: Duration,
    ) -> Result<LimitMenuDismissOutcome, ClientError> {
        if self.descriptor().session_class != SessionClass::Managed {
            return Err(ClientError::transport(
                "hmux_limit_menu_dismiss_requires_managed",
                "limit menu dismiss requires a managed session",
            ));
        }
        if !self
            .descriptor()
            .lists_capability(LIMIT_MENU_DISMISS_CAPABILITY)
        {
            return Ok(LimitMenuDismissOutcome::Unsupported);
        }
        let proof = self.managed_attach_authorization_proof()?;
        let deadline = Instant::now() + timeout;
        let optional_capabilities = [
            LIMIT_MENU_DISMISS_CAPABILITY,
            AGENT_RUNTIME_STATE_CAPABILITY,
            MANAGED_AUTHORIZATION_GRANT_CAPABILITY,
            SCREEN_SNAPSHOT_PROFILE_CAPABILITY,
        ];
        let options = ConnectionOptions::new(LocalAttachRole::Observer, Some(proof))
            .with_optional_capabilities(&optional_capabilities)
            .with_initial_snapshot_profile(Some(ScreenSnapshotProfile::ViewportOnly))
            .with_handshake_deadline(deadline);
        let mut connection = self.connect_with_options(options)?;
        if !connection.supports(LIMIT_MENU_DISMISS_CAPABILITY) {
            let _ = connection.detach("limit_menu_dismiss_unsupported");
            return Ok(LimitMenuDismissOutcome::Unsupported);
        }
        let initial_state = connection
            .initial_snapshot()
            .and_then(|snapshot| snapshot.agent_runtime_state.as_ref());
        let initial_revision = initial_state.map(|state| state.revision).unwrap_or(0);
        let mut closed_after_initial = false;

        let request_id = next_dismiss_request_id();
        connection.writer().send_before(
            FrameBody::DismissLimitMenu(DismissLimitMenu {
                request_id: request_id.clone(),
            }),
            deadline,
        )?;
        loop {
            match connection.read_body_before(deadline)? {
                FrameBody::DismissLimitMenuReceipt(receipt) if receipt.request_id == request_id => {
                    match receipt.state {
                        DismissLimitMenuState::Written => break,
                        DismissLimitMenuState::Refused => {
                            let _ = connection.detach("limit_menu_dismiss_refused");
                            return Ok(LimitMenuDismissOutcome::Refused(
                                receipt.reason.unwrap_or(DismissLimitMenuRefusal::Unknown),
                            ));
                        }
                        DismissLimitMenuState::Failed => {
                            let _ = connection.detach("limit_menu_dismiss_failed");
                            return Err(ClientError::transport(
                                "hmux_limit_menu_dismiss_failed",
                                format!("Hmux limit menu dismiss failed ({:?})", receipt.reason),
                            ));
                        }
                    }
                }
                FrameBody::DismissLimitMenuReceipt(_) => {
                    let _ = connection.detach("limit_menu_dismiss_uncorrelated");
                    return Err(ClientError::transport(
                        "hmux_limit_menu_dismiss_uncorrelated",
                        "Hmux Host returned a limit menu dismiss receipt for another request",
                    ));
                }
                FrameBody::AgentRuntimeState(state) if state.revision > initial_revision => {
                    if state.lifecycle != AgentRuntimeLifecycle::Running {
                        let _ = connection.detach("limit_menu_dismiss_exited");
                        return Ok(LimitMenuDismissOutcome::Refused(
                            DismissLimitMenuRefusal::HostExiting,
                        ));
                    }
                    closed_after_initial = state.limit_menu_since_unix_ms.is_none();
                }
                FrameBody::Exit(_) => {
                    let _ = connection.detach("limit_menu_dismiss_exited");
                    return Ok(LimitMenuDismissOutcome::Refused(
                        DismissLimitMenuRefusal::HostExiting,
                    ));
                }
                FrameBody::Error(error) => {
                    let _ = connection.detach("limit_menu_dismiss_error");
                    return Err(host_refused(error));
                }
                _ => {}
            }
        }
        if closed_after_initial {
            let _ = connection.detach("limit_menu_dismiss_closed");
            return Ok(LimitMenuDismissOutcome::Closed);
        }
        if !close_wait.is_zero() {
            let close_deadline = Instant::now() + close_wait;
            loop {
                match connection.read_body_before(close_deadline) {
                    Ok(FrameBody::AgentRuntimeState(state)) => {
                        if state.lifecycle != AgentRuntimeLifecycle::Running {
                            let _ = connection.detach("limit_menu_dismiss_exited");
                            return Ok(LimitMenuDismissOutcome::EscapeWritten);
                        }
                        if state.limit_menu_since_unix_ms.is_none() {
                            let _ = connection.detach("limit_menu_dismiss_closed");
                            return Ok(LimitMenuDismissOutcome::Closed);
                        }
                    }
                    Ok(FrameBody::Exit(_)) => {
                        let _ = connection.detach("limit_menu_dismiss_exited");
                        return Ok(LimitMenuDismissOutcome::EscapeWritten);
                    }
                    Ok(_) => {}
                    Err(_) => break,
                }
            }
        }
        let _ = connection.detach("limit_menu_dismiss_written");
        Ok(LimitMenuDismissOutcome::EscapeWritten)
    }
}

fn next_dismiss_request_id() -> String {
    static SEQUENCE: AtomicU64 = AtomicU64::new(1);
    format!(
        "limit_menu_dismiss_{}_{}",
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    )
}
