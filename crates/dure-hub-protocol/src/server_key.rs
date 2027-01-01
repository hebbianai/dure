//! The phone supplies only its public key. The computer chooses server access.

use crate::frame::{self, FrameError, MAX_HELLO_BYTES};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};

/// One OpenSSH Ed25519 key, with neither options nor a comment.
#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct ServerKey(String);

impl ServerKey {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for ServerKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<redacted>")
    }
}

impl std::str::FromStr for ServerKey {
    type Err = &'static str;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        // RFC 8709: two SSH strings, the algorithm and a 32-byte key.
        const HEADER: &[u8] = b"\0\0\0\x0bssh-ed25519\0\0\0\x20";
        let mut blob = [0; 51];
        if let Some(encoded) = text.strip_prefix("ssh-ed25519 ")
            && encoded.len() == 68
            && STANDARD.decode_slice(encoded, &mut blob) == Ok(blob.len())
            && blob.starts_with(HEADER)
        {
            Ok(Self(text.to_owned()))
        } else {
            Err("Invalid Ed25519 public key")
        }
    }
}

impl<'de> Deserialize<'de> for ServerKey {
    fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        String::deserialize(input)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

/// A bad field must never cost the phone its pairing.
pub(crate) fn optional<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> Result<Option<ServerKey>, D::Error> {
    let value = serde_json::Value::deserialize(input)?;
    Ok(serde_json::from_value(value).ok())
}

pub const HUB_SERVER_KEY_VERSION: u16 = 1;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct HubServerKeyResult {
    pub hub_server_key_version: u16,
    pub saved: bool,
}

impl HubServerKeyResult {
    #[must_use]
    pub fn of(saved: bool) -> Self {
        Self {
            hub_server_key_version: HUB_SERVER_KEY_VERSION,
            saved,
        }
    }
}

pub fn encode(result: &HubServerKeyResult) -> Result<Vec<u8>, FrameError> {
    frame::encode(result, MAX_HELLO_BYTES)
}

pub fn read<R: std::io::Read>(reader: &mut R) -> Result<HubServerKeyResult, FrameError> {
    let result: HubServerKeyResult = frame::read(reader, MAX_HELLO_BYTES)?;
    if result.hub_server_key_version != HUB_SERVER_KEY_VERSION {
        return Err(FrameError::Malformed("Unsupported server key answer"));
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hello::{self, HubRequest};
    use serde_json::json;

    #[test]
    fn a_request_carries_only_the_key_and_debug_omits_it() {
        let text =
            "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJdD7y3aLq454yWBdwLWbieU1ebz9/cu7/QEXn9OIeZJ";
        let request = HubRequest::ServerKeyV1 {
            public_key: Some(text.parse().unwrap()),
        };
        let bytes = hello::encode_hello_for("token", request.clone()).unwrap();
        let heard = hello::read_hello(&mut bytes.as_slice()).unwrap();
        assert_eq!(heard.request, request);
        assert!(json!(heard.request) == json!({"kind":"server_key_v1","public_key":text}));
        assert!(!format!("{heard:?}").contains(text));
        assert!(serde_json::from_value::<ServerKey>(json!("not a key")).is_err());
    }

    #[test]
    fn saved_and_refused_are_versioned() {
        for saved in [true, false] {
            let answer = HubServerKeyResult::of(saved);
            let bytes = encode(&answer).unwrap();
            assert_eq!(read(&mut bytes.as_slice()).unwrap(), answer);
        }
        let reply = |version| {
            let doc = json!({"hub_server_key_version":version, "saved":true, "future":1});
            read(&mut frame::encode(&doc, MAX_HELLO_BYTES).unwrap().as_slice())
        };
        assert!(reply(1).unwrap().saved);
        assert!(reply(2).is_err());
    }
}
