//! Between a promising Attach acknowledgement and the first Hmux byte.
//! Without the promise, even a frame resembling this one belongs to Hmux.

use crate::frame::{self, FrameError};
use serde::{Deserialize, Serialize};

const MAX_OUTCOME_BYTES: usize = 1024;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Outcome {
    Opened,
    Failed { code: Failure },
}

/// Never carry a transport error or any details of the host to the phone.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Failure {
    Verify,
    Capabilities,
    Start,
    NotTold,
    Password,
    RsaHostKey,
    RsaLogin,
    NoKeyFile,
    KeyLocked,
    KeyUnusable,
    Untrusted,
    Revoked,
    Route,
    OtherHostKey,
    LoginRefused,
    Unreachable,
    OtherHost,
    #[serde(other)]
    Unknown,
}

impl Failure {
    /// The wire spelling for logs that accept only static codes.
    #[must_use]
    pub fn code(self) -> &'static str {
        match self {
            Self::Verify => "verify",
            Self::Capabilities => "capabilities",
            Self::Start => "start",
            Self::NotTold => "not_told",
            Self::Password => "password",
            Self::RsaHostKey => "rsa_host_key",
            Self::RsaLogin => "rsa_login",
            Self::NoKeyFile => "no_key_file",
            Self::KeyLocked => "key_locked",
            Self::KeyUnusable => "key_unusable",
            Self::Untrusted => "untrusted",
            Self::Revoked => "revoked",
            Self::Route => "route",
            Self::OtherHostKey => "other_host_key",
            // Not a refusal: login_refused
            Self::LoginRefused => "login_refused",
            Self::Unreachable => "unreachable",
            Self::OtherHost => "other_host",
            Self::Unknown => "unknown",
        }
    }
}

impl Outcome {
    pub fn encode(self) -> Result<Vec<u8>, FrameError> {
        frame::encode(&self, MAX_OUTCOME_BYTES)
    }

    pub fn read(reader: &mut impl std::io::Read) -> Result<Self, FrameError> {
        frame::read(reader, MAX_OUTCOME_BYTES)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_log_code_is_the_failure_on_the_wire() {
        use Failure::*;
        for failure in [
            Verify,
            Capabilities,
            Start,
            NotTold,
            Password,
            RsaHostKey,
            RsaLogin,
            NoKeyFile,
            KeyLocked,
            KeyUnusable,
            Untrusted,
            Revoked,
            Route,
            OtherHostKey,
            LoginRefused,
            Unreachable,
            OtherHost,
            Unknown,
        ] {
            assert_eq!(serde_json::to_value(failure).unwrap(), failure.code());
        }
    }

    #[test]
    fn attach_outcome_is_bounded_and_accepts_future_codes_and_fields() {
        let body = br#"{"kind":"failed","code":"future","detail":"ignored"}"#;
        let bytes = frame::encode_bytes(body, MAX_OUTCOME_BYTES).unwrap();
        assert_eq!(
            Outcome::read(&mut bytes.as_slice()).unwrap(),
            Outcome::Failed {
                code: Failure::Unknown
            }
        );
        let prefix = (MAX_OUTCOME_BYTES as u32 + 1).to_be_bytes();
        assert!(matches!(
            Outcome::read(&mut prefix.as_slice()),
            Err(FrameError::OutOfRange { .. })
        ));
    }
}
