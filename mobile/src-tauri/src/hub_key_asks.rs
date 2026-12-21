//! A server key that waits on the person, answered from this phone (#1787).
//!
//! The computer lists the asks in its catalog (`HubProbe::ssh_key_asks`) and
//! takes an answer where it says `ssh_key_answer`. The screen checks the
//! owner before it accepts; this only carries the answer and its result.

use crate::hub_client::HubClientError;
use crate::hub_conversation::{client_error, with_stream};
use crate::CommandError;
use dure_hub_protocol::hello::{self, HubRequest};
use dure_hub_protocol::ssh_key_ask::{
    self, HubSshKeyAnswerResult, SshKeyAnswer, SshKeyAnswerOutcome,
};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};

/// One waiting key, as the screen draws it. The protocol's
/// `HubSshKeyAsk`, moved here as every catalog fact is: the protocol is what
/// the two apps agreed, this is the shape of this app's screen.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HubProbeKeyAsk {
    pub host_id: String,
    pub host_label: Option<String>,
    /// The known_hosts name the key would be filed under.
    pub name: String,
    pub key_type: String,
    pub fingerprint: String,
    /// With the three above, names the ask an answer is for.
    pub since: String,
    pub asked_by: Option<String>,
    /// Whether this phone may accept it. The computer checks again.
    pub plain: bool,
}

impl From<&dure_hub_protocol::ssh_key_ask::HubSshKeyAsk> for HubProbeKeyAsk {
    fn from(ask: &dure_hub_protocol::ssh_key_ask::HubSshKeyAsk) -> Self {
        Self {
            host_id: ask.host_id.clone(),
            host_label: ask.host_label.clone(),
            name: ask.name.clone(),
            key_type: ask.key_type.clone(),
            fingerprint: ask.fingerprint.clone(),
            since: ask.since.clone(),
            asked_by: ask.asked_by.clone(),
            plain: ask.plain,
        }
    }
}

/// The ask an answer is for, as the screen names it.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KeyAnswerInput {
    host_id: String,
    name: String,
    fingerprint: String,
    since: String,
    accept: bool,
}

fn key_answer_request(input: KeyAnswerInput) -> HubRequest {
    HubRequest::SshKeyAnswerV1 {
        answer: SshKeyAnswer {
            host_id: input.host_id,
            name: input.name,
            fingerprint: input.fingerprint,
            since: input.since,
            accept: input.accept,
        },
    }
}

/// The computer may have acted on an answer it took and then lost: the
/// screen reads the asks again and sees what became of it.
fn unheard() -> HubSshKeyAnswerResult {
    HubSshKeyAnswerResult::new(SshKeyAnswerOutcome::Unknown)
}

/// One answer on an open stream. `Err` while the greeting is not yet fully
/// written, since the computer can't act on part of a frame, and for a clean
/// close before the ack, which a computer sends only to a phone it removed:
/// it acted on nothing. After the greeting any other failure is `unknown`:
/// the computer acks before it acts, so a lost ack or a lost answer may come
/// after it acted.
fn key_answer_on_stream<S: Read + Write>(
    stream: &mut S,
    token: &str,
    request: HubRequest,
) -> Result<HubSshKeyAnswerResult, CommandError> {
    let framed = hello::encode_phone_hello_for(token, request).map_err(|error| CommandError {
        code: "hub_protocol".to_string(),
        message: error.to_string(),
    })?;
    stream
        .write_all(&framed)
        .and_then(|()| stream.flush())
        .map_err(|error| client_error(&HubClientError::Unreachable(error.to_string())))?;
    match crate::hub_client::read_ack_or_refusal(stream) {
        Ok(_) => {}
        Err(error @ (HubClientError::Silent | HubClientError::Refused)) => {
            return Err(client_error(&error));
        }
        Err(_) => return Ok(unheard()),
    }
    Ok(ssh_key_ask::read(stream).unwrap_or_else(|_| unheard()))
}

/// Accept or decline one server key on the computer behind `id`. The screen
/// has checked the owner for an accept before it calls this.
#[tauri::command]
pub async fn hub_ssh_key_answer(
    app: tauri::AppHandle,
    id: String,
    input: KeyAnswerInput,
) -> Result<HubSshKeyAnswerResult, CommandError> {
    let request = key_answer_request(input);
    with_stream(&app, &id, move |mut stream, token| {
        key_answer_on_stream(&mut stream, token, request)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    use std::io::Cursor;

    fn vector() -> Value {
        serde_json::from_str(include_str!(
            "../../../crates/dure-hub-protocol/testdata/ssh-key-ask-v1.json"
        ))
        .unwrap()
    }

    /// A stream that hands back `answer` and keeps what was written.
    struct Scripted {
        answer: Cursor<Vec<u8>>,
        written: Vec<u8>,
    }

    impl Read for Scripted {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.answer.read(buf)
        }
    }

    impl Write for Scripted {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.written.extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn ack() -> Vec<u8> {
        hello::encode_ack("device-1", "phone").unwrap()
    }

    /// The screen's answer goes out as the shared vector's request, and the
    /// result comes back as the computer framed it.
    #[test]
    fn an_answer_is_the_shared_request_and_reads_its_result() {
        let vector = vector();
        let input: KeyAnswerInput = serde_json::from_value(json!({
            "hostId": "host-1",
            "name": "[db.example]:2222",
            "fingerprint": "SHA256:x80AO2xVZ5LZayXYSMt7RXjxipgrIW+ISwM7oACcd2A",
            "since": "2026-12-15T03:01:00Z",
            "accept": true,
        }))
        .unwrap();
        let request = key_answer_request(input);
        assert_eq!(serde_json::to_value(&request).unwrap(), vector["request"]);

        let result: HubSshKeyAnswerResult =
            serde_json::from_value(vector["results"][0].clone()).unwrap();
        let mut answer = ack();
        answer.extend(ssh_key_ask::encode(&result).unwrap());
        let mut stream = Scripted {
            answer: Cursor::new(answer),
            written: Vec::new(),
        };
        let read = key_answer_on_stream(&mut stream, &"A".repeat(43), request.clone()).unwrap();
        assert_eq!(read, result);
        assert!(!stream.written.is_empty());

        // An ack and nothing after it: the computer may have acted.
        let mut stream = Scripted {
            answer: Cursor::new(ack()),
            written: Vec::new(),
        };
        let lost = key_answer_on_stream(&mut stream, &"A".repeat(43), request).unwrap();
        assert_eq!(lost.outcome, SshKeyAnswerOutcome::Unknown);
    }

    /// A clean close or explicit refusal before the ack means the computer
    /// acted on nothing; a stream that just ends may have come after it acted.
    #[test]
    fn a_removed_phone_hears_so_and_a_lost_ack_is_unknown() {
        let request = key_answer_request(serde_json::from_value(json!({
            "hostId": "host-1", "name": "db", "fingerprint": "SHA256:x", "since": "t", "accept": true,
        })).unwrap());
        let mut closed = Scripted {
            answer: Cursor::new(Vec::new()),
            written: Vec::new(),
        };
        let silent =
            key_answer_on_stream(&mut closed, &"A".repeat(43), request.clone()).unwrap_err();
        assert_eq!(silent.code, client_error(&HubClientError::Silent).code);
        let refusal = dure_hub_protocol::frame::encode_bytes(
            br#"{"frame":"refused","document":{"refused":"revoked"}}"#,
            dure_hub_protocol::frame::MAX_HELLO_BYTES,
        )
        .unwrap();
        let mut refused = Scripted {
            answer: Cursor::new(refusal),
            written: Vec::new(),
        };
        let removed =
            key_answer_on_stream(&mut refused, &"A".repeat(43), request.clone()).unwrap_err();
        assert_eq!(removed.code, client_error(&HubClientError::Refused).code);
        let mut cut = Scripted {
            answer: Cursor::new(vec![0, 0]),
            written: Vec::new(),
        };
        let lost = key_answer_on_stream(&mut cut, &"A".repeat(43), request).unwrap();
        assert_eq!(lost.outcome, SshKeyAnswerOutcome::Unknown);
    }

    /// The catalog's asks reach the screen field for field.
    #[test]
    fn the_asks_reach_the_screen_as_the_catalog_carries_them() {
        let vector = vector();
        let catalog: dure_hub_protocol::catalog::HubCatalog =
            serde_json::from_value(vector["catalog"].clone()).unwrap();
        let shown: Vec<HubProbeKeyAsk> = catalog
            .ssh_key_asks
            .iter()
            .map(HubProbeKeyAsk::from)
            .collect();
        let written = serde_json::to_value(&shown).unwrap();
        assert_eq!(written[0]["host_label"], "Build box (eu)");
        assert_eq!(written[1]["host_label"], Value::Null);
        assert_eq!(written[1]["plain"], false);
        assert_eq!(written[0]["since"], vector["request"]["since"]);
    }

    /// The screen names only the ask; anything else is refused.
    #[test]
    fn an_answer_names_only_the_ask() {
        let extra = json!({
            "hostId": "host-1", "name": "db", "fingerprint": "SHA256:x", "since": "t",
            "accept": true, "token": "kept by the phone",
        });
        assert!(serde_json::from_value::<KeyAnswerInput>(extra).is_err());
    }
}
