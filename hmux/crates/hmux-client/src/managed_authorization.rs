use crate::connection::{ConnectionOptions, LocalAttachRole};
use crate::error::{GRANT_TIMEOUT_CODE, host_refused};
use crate::{ClientError, LocalSession, SessionClass};
use hmux_session_protocol::{
    FrameBody, MANAGED_AUTHORIZATION_GRANT_CAPABILITY, ManagedAuthorizationGrantRequest,
};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

const GRANT_RECEIPT_TIMEOUT: Duration = Duration::from_secs(3);

impl LocalSession {
    /// Select the managed attach proof supported by this exact Host.
    ///
    /// Current Hosts mint a short-lived one-use grant. Older Hosts, including
    /// the Windows compatibility runtime, authenticate the same attach with
    /// the manifest token. Keeping that choice here prevents local product and
    /// SSH gateway callers from maintaining separate capability fallbacks.
    pub fn managed_attach_authorization_proof(&self) -> Result<String, ClientError> {
        self.managed_attach_authorization_proof_with_deadline(None)
    }

    /// Bounded variant of [`Self::managed_attach_authorization_proof`].
    pub fn managed_attach_authorization_proof_before(
        &self,
        deadline: Instant,
    ) -> Result<String, ClientError> {
        self.managed_attach_authorization_proof_with_deadline(Some(deadline))
    }

    fn managed_attach_authorization_proof_with_deadline(
        &self,
        deadline: Option<Instant>,
    ) -> Result<String, ClientError> {
        if self.descriptor().session_class != SessionClass::Managed {
            return Err(ClientError::transport(
                "hmux_managed_attach_protocol",
                "managed attach authorization requires a managed session",
            ));
        }
        if self
            .descriptor()
            .capabilities
            .iter()
            .any(|capability| capability == MANAGED_AUTHORIZATION_GRANT_CAPABILITY)
        {
            self.request_managed_authorization_grant_with_deadline(deadline)
        } else {
            self.capability_token()
                .ok_or_else(|| {
                    ClientError::transport(
                        "hmux_managed_attach_protocol",
                        "managed session has no attach capability",
                    )
                })
                .map(str::to_string)
        }
    }

    /// Request one short-lived, single-use managed authorization proof over a
    /// local same-user connection. Runtime brokers use this primitive; the
    /// proof never enters discovery or product-facing state.
    pub fn request_managed_authorization_grant(&self) -> Result<String, ClientError> {
        self.request_managed_authorization_grant_with_deadline(None)
    }

    /// Bounded variant of [`Self::request_managed_authorization_grant`]: bounds
    /// dial, handshake, grant write, receipt read, and detach to `deadline`
    /// (and never longer than `GRANT_RECEIPT_TIMEOUT` per attempt).
    pub fn request_managed_authorization_grant_before(
        &self,
        deadline: Instant,
    ) -> Result<String, ClientError> {
        self.request_managed_authorization_grant_with_deadline(Some(deadline))
    }

    fn request_managed_authorization_grant_with_deadline(
        &self,
        deadline: Option<Instant>,
    ) -> Result<String, ClientError> {
        if self.descriptor().session_class != SessionClass::Managed
            || !self
                .descriptor()
                .capabilities
                .iter()
                .any(|capability| capability == MANAGED_AUTHORIZATION_GRANT_CAPABILITY)
        {
            return Err(ClientError::MissingCapability {
                capability: MANAGED_AUTHORIZATION_GRANT_CAPABILITY,
            });
        }
        let mut options = ConnectionOptions::new(LocalAttachRole::Observer, None)
            .with_optional_capabilities(&[MANAGED_AUTHORIZATION_GRANT_CAPABILITY]);
        if let Some(limit) = deadline {
            options =
                options.with_handshake_deadline(limit.min(Instant::now() + GRANT_RECEIPT_TIMEOUT));
        }
        let mut connection = self.connect_with_options(options)?;
        if !connection.supports(MANAGED_AUTHORIZATION_GRANT_CAPABILITY) {
            return Err(ClientError::MissingCapability {
                capability: MANAGED_AUTHORIZATION_GRANT_CAPABILITY,
            });
        }
        let default_deadline = Instant::now() + GRANT_RECEIPT_TIMEOUT;
        let grant_deadline = deadline.map_or(default_deadline, |limit| limit.min(default_deadline));
        let request_id = next_grant_request_id();
        connection.writer().send_before(
            FrameBody::ManagedAuthorizationGrantRequest(ManagedAuthorizationGrantRequest {
                request_id: request_id.clone(),
            }),
            grant_deadline,
        )?;

        let proof = loop {
            let remaining = grant_deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(ClientError::transport(
                    GRANT_TIMEOUT_CODE,
                    "Hmux Host did not mint a managed authorization grant",
                ));
            }
            connection.set_read_timeout(Some(remaining))?;
            if deadline.is_some() {
                connection.set_completion_timeout(Some(remaining));
            }
            match connection.read_body()? {
                FrameBody::ManagedAuthorizationGrantReceipt(receipt)
                    if receipt.request_id == request_id =>
                {
                    break receipt.authorization_proof_reference;
                }
                FrameBody::ManagedAuthorizationGrantReceipt(_) => {
                    return Err(ClientError::transport(
                        "hmux_managed_authorization_grant_uncorrelated",
                        "Hmux Host returned a managed grant for another request",
                    ));
                }
                FrameBody::Error(error) => return Err(host_refused(error)),
                _ => {}
            }
        };
        let _ = connection.detach_before("managed_authorization_grant_complete", grant_deadline);
        Ok(proof)
    }
}

fn next_grant_request_id() -> String {
    static REQUEST_SEQUENCE: AtomicU64 = AtomicU64::new(1);
    format!(
        "managed_authorization_grant_{}_{}",
        std::process::id(),
        REQUEST_SEQUENCE.fetch_add(1, Ordering::Relaxed)
    )
}
