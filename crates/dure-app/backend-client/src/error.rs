//! The one error a backend request fails with: a stable code, a message and,
//! for some codes, details.
use serde::Serialize;
use serde_json::Value;

use crate::local_stream::PeerRefused;
use crate::{ProfileTransport, SelectedProfile};

/// An isolated request for which the transport could not open a connection.
pub const BACKEND_NOT_CONNECTED: &str = "backend_transport_not_connected";

/// The code a replaced backend fails a request with.
pub const BACKEND_REPLACED_CODE: &str = "backend_transport_generation_mismatch";

#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DureBackendTransportError {
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<Value>,
    /// The request's final newline never reached the SSH child. Only the
    /// writer can establish this, including when the deadline interrupts it.
    #[serde(skip)]
    pub(crate) incomplete_ssh_write: bool,
}

impl DureBackendTransportError {
    /// If the first connection could have carried a submission, a refusal
    /// during recovery cannot tell the caller that nothing was sent.
    pub fn isolated_failure(self, prior: Option<Self>) -> Self {
        prior
            .filter(|e| {
                self.code == "backend_transport_peer_untrusted" && e.code != BACKEND_NOT_CONNECTED
            })
            .unwrap_or(self)
    }

    pub fn untrusted_peer() -> Self {
        Self::new(
            "backend_transport_peer_untrusted",
            "the local backend peer is not trusted",
        )
    }

    pub fn new(code: &str, message: &str) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            details: None,
            incomplete_ssh_write: false,
        }
    }

    /// The backend the profile pins was replaced on its host by another
    /// generation (#1932): the host's gateway said so, or the same backend
    /// answered at another generation. The CLI gives the same code.
    pub fn backend_replaced() -> Self {
        Self::new(
            BACKEND_REPLACED_CODE,
            "the backend this profile pins was replaced on its host",
        )
    }

    /// The backend's or the transport's code, for a native caller to branch on.
    pub fn code(&self) -> &str {
        &self.code
    }

    /// For the person at this computer. What a route says went wrong names
    /// their jump hosts and addresses: anything else gets
    /// [`Self::message_without_route`].
    pub fn message(&self) -> &str {
        &self.message
    }

    /// SSH reached the server but could not sign in with the keys offered.
    pub fn login_denied(&self) -> bool {
        self.ssh_ended_with("login", "denied")
    }

    /// SSH reached a server that showed none of the keys the profile pins.
    fn server_key_refused(&self) -> bool {
        self.ssh_ended_with("serverKey", "refused")
    }

    fn ssh_ended_with(&self, what: &str, how: &str) -> bool {
        self.code == "backend_transport_ssh_failed"
            && self
                .details
                .as_ref()
                .is_some_and(|details| details[what] == how)
    }

    /// Whether the route to the backend's server said why it failed. A new
    /// connection takes the same route and is told the same.
    pub fn of_route(&self) -> bool {
        self.details
            .as_ref()
            .is_some_and(|details| details.get("routeCode").is_some())
    }

    /// A native answer's SSH exchange failed without a receipt. The Host may
    /// already have handed over the answers or typed the key. Only a clear
    /// refusal before delivery leaves the original connection error.
    pub fn unconfirmed_ssh_answer(
        &self,
        selected: &SelectedProfile,
        operation: &str,
    ) -> Option<Self> {
        if matches!(selected.profile.transport, ProfileTransport::Ssh { .. })
            && matches!(
                operation,
                "agent_runtime.native.answer_questions"
                    | "agent_runtime.native.answer_question"
                    | "agent_runtime.native.answer"
            )
            && !self.incomplete_ssh_write
            && !self.of_route()
            && !self.login_denied()
            && !self.server_key_refused()
            && self.code != BACKEND_REPLACED_CODE
        {
            Some(Self::new(
                "agent_runtime_native_answer_unconfirmed",
                &self.message,
            ))
        } else {
            None
        }
    }

    /// This computer's `ssh` wouldn't use the profile's key file, and `why` says
    /// which file that is.
    #[cfg(windows)]
    pub(crate) fn refused_key(code: &str, why: &str) -> Self {
        Self::with_details(code, why, Some(serde_json::json!({ "keyFile": "refused" })))
    }

    fn of_key_file(&self) -> bool {
        self.details
            .as_ref()
            .is_some_and(|details| details.get("keyFile").is_some())
    }

    /// The message for a log, a phone or another computer: of a route, only
    /// that it failed, and of a key file, not which.
    pub fn message_without_route(&self) -> &str {
        if self.of_route() {
            "the route to the backend's server failed"
        } else if self.of_key_file() {
            "ssh doesn't use the profile's key file"
        } else {
            &self.message
        }
    }

    /// The capability the selected backend does not declare, when that is
    /// why the request was refused before it was sent.
    pub fn missing_capability(&self) -> Option<&str> {
        (self.code == "backend_transport_capability_missing")
            .then(|| self.details.as_ref()?.get("capability")?.as_str())
            .flatten()
    }

    pub fn with_details(code: &str, message: &str, details: Option<Value>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            details,
            incomplete_ssh_write: false,
        }
    }
}

impl From<PeerRefused> for DureBackendTransportError {
    fn from(refused: PeerRefused) -> Self {
        // On Windows a backend takes a new pipe name at every start, so the
        // recorded name is no longer the backend's: it ended, or it is starting.
        if cfg!(windows) && refused == PeerRefused::OtherAccount {
            return Self::new(
                "backend_transport_unavailable",
                "the local backend is not at its recorded address",
            );
        }
        let mut error = Self::untrusted_peer();
        // The one reason a person can end.
        if refused == PeerRefused::OtherRights {
            error.message = refused.to_string();
        }
        error
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_refused_retry_is_definitive_only_if_the_first_connection_never_opened() {
        let refused = DureBackendTransportError::untrusted_peer;
        let failure = |code| DureBackendTransportError::new(code, "unavailable");
        assert_eq!(refused().isolated_failure(None), refused());
        assert_eq!(
            refused().isolated_failure(Some(failure(BACKEND_NOT_CONNECTED))),
            refused()
        );
        for code in [
            "backend_transport_eof",
            "backend_transport_timeout",
            "backend_transport_unavailable",
        ] {
            assert_eq!(
                refused().isolated_failure(Some(failure(code))),
                failure(code)
            );
        }
    }

    #[test]
    fn a_refused_key_file_is_named_only_at_this_computer() {
        let details = Some(json!({ "keyFile": "refused" }));
        let error = DureBackendTransportError::with_details("code", "C:/keys/work", details);
        assert_eq!(error.message(), "C:/keys/work");
        assert!(!error.message_without_route().contains("keys"));
    }

    #[test]
    fn a_peer_with_other_rights_is_refused_with_what_to_do() {
        let error = DureBackendTransportError::from(PeerRefused::OtherRights);
        assert_eq!(error.code, DureBackendTransportError::untrusted_peer().code);
        assert!(error.message.contains("start both the same way"));
        assert_eq!(
            DureBackendTransportError::from(PeerRefused::Unknown),
            DureBackendTransportError::untrusted_peer()
        );
    }

    #[test]
    fn a_recorded_pipe_that_is_not_ours_is_no_backend_and_such_a_socket_is_refused() {
        let code = DureBackendTransportError::from(PeerRefused::OtherAccount).code;
        let expected = match cfg!(windows) {
            true => "backend_transport_unavailable",
            false => "backend_transport_peer_untrusted",
        };
        assert_eq!(code, expected);
    }

    #[test]
    fn a_route_that_failed_is_told_elsewhere_without_its_names() {
        let sentence = "the connection to the jump host bastion-2 was refused";
        let error = DureBackendTransportError::with_details(
            "backend_transport_ssh_route_failed",
            sentence,
            Some(json!({
                "routeCode": "hmux_ssh_jump_host_failed",
                "jumpHost": { "name": "bastion-2", "failure": "refused" },
            })),
        );
        assert!(error.of_route());
        assert_eq!(error.message(), sentence);
        assert!(!error.message_without_route().contains("bastion-2"));
        let other = DureBackendTransportError::backend_replaced();
        assert!(!other.of_route());
        assert_eq!(other.message_without_route(), other.message());
    }
}
