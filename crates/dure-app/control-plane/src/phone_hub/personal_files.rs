//! Files in the personal workspace (#2651), over the same link as its other
//! operations, each request well under the link's 256 KiB:
//!
//! - `team.personal_upload`, in three steps:
//!   - `{"do":"begin","conversation","name","clientId","bytes","sha256"}`,
//!     with `agent` as for a command, answers `{"upload"}`. With no
//!     `conversation`, it is an agent's file for its person, as `dure
//!     notify --file` sends one: in their direct conversation, from the
//!     agent this backend finds for `agent` as it finds a notice's sender;
//!   - `{"do":"part","upload","offset","data"}` brings the next at most
//!     128 KiB, in base64 and in order, and answers `{"received"}`;
//!   - `{"do":"end","upload"}` answers the core's `uploaded` reply with the
//!     file's id, or its refusal. Its bytes are kept with it, or go.
//!   - `{"do":"cancel","upload"}` lets go of one that will not end, and
//!     answers `{"cancelled"}`: whether one was coming in.
//!
//!   An agent's file for its person is refused while that agent may send
//!   its person nothing more for a while, as `dure notify` would refuse its
//!   words: nothing is kept that no message will carry.
//! - `team.personal_file`: `{"conversation","seq","attachment","offset",
//!   "limit"}` answers `{"file","data","more"}`: the file as the message
//!   carries it, at most 128 KiB of its bytes from `offset` in base64, and
//!   whether more follow. The rules are asked first, as for any read.
//!
//! A file's media type is what its bytes say, never what its sender wrote.

use std::time::Instant;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use dure_team::file::MAX_PART_BYTES;
use dure_team::id::{AgentRef, AttachmentId, ClientId, HomeId, ResourceId};
use serde::Deserialize;
use serde_json::{Value, json};

use super::personal_ops::{Versioned, decided, opened, parse, personal_error, who};
use crate::caller_agent_claim::CallerAgentClaimV1;
use crate::team::{Beginning, Carried, Decided, Opened, PersonalWorkspace, UploadError, Who};
use crate::{BackendDispatchError, ServiceState};

pub(crate) const UPLOAD: &str = "team.personal_upload";
pub(crate) const FILE: &str = "team.personal_file";

pub(super) async fn serve(
    state: &ServiceState,
    given: Option<&std::sync::Arc<PersonalWorkspace>>,
    operation: &str,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    match operation {
        UPLOAD => upload(state, given, body).await,
        FILE => file(state, given, body).await,
        _ => Err(BackendDispatchError::terminal("team_operation_unknown")),
    }
}

async fn upload(
    state: &ServiceState,
    given: Option<&std::sync::Arc<PersonalWorkspace>>,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let step = body.get("do").and_then(Value::as_str);
    let (opened, home) = opened(state, given).await?;
    match step {
        Some("begin") => {
            let request: Begin = parse(body)?;
            if !sha256(&request.sha256) {
                return Err(BackendDispatchError::terminal("team_request_invalid"));
            }
            let (who, conversation) = match request.conversation {
                Some(conversation) => (who(state, request.agent.as_ref()).await?, conversation),
                None => match to_person(state, &opened, &home, request.agent.as_ref()).await? {
                    Decided::Done(at) => at,
                    refused => return Ok(decided(refused, |_| Value::Null)),
                },
            };
            let beginning = Beginning {
                who,
                conversation,
                name: request.name,
                client_id: request.client_id,
                bytes: request.bytes,
                sha256: request.sha256,
            };
            let begun = opened.begin_upload(beginning).map_err(upload_error)?;
            Ok(decided(
                begun,
                |upload| json!({ "schemaVersion": 1, "upload": upload }),
            ))
        }
        Some("part") => {
            let request: Part = parse(body)?;
            let data = STANDARD
                .decode(request.data.as_bytes())
                .map_err(|_| BackendDispatchError::terminal("team_request_invalid"))?;
            let received = opened
                .upload_part(&request.upload, request.offset, &data)
                .map_err(upload_error)?;
            Ok(json!({ "schemaVersion": 1, "received": received }))
        }
        Some("end") => {
            let request: End = parse(body)?;
            let ended = opened
                .end_upload(&home, &request.upload)
                .await
                .map_err(upload_error)?;
            Ok(decided(
                ended,
                |reply| json!({ "schemaVersion": 1, "reply": reply }),
            ))
        }
        Some("cancel") => {
            let request: End = parse(body)?;
            let cancelled = opened.cancel_upload(&request.upload);
            Ok(json!({ "schemaVersion": 1, "cancelled": cancelled }))
        }
        _ => Err(BackendDispatchError::terminal("team_request_invalid")),
    }
}

async fn file(
    state: &ServiceState,
    given: Option<&std::sync::Arc<PersonalWorkspace>>,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let request: FileRequest = parse(body)?;
    let (opened, home) = opened(state, given).await?;
    let who = who(state, request.agent.as_ref()).await?;
    let file = Carried {
        conversation: request.conversation,
        seq: request.seq,
        attachment: request.attachment,
    };
    let limit = request.limit.min(MAX_PART_BYTES);
    let read = opened
        .read_file(&home, who, file, request.offset, limit)
        .await
        .map_err(personal_error)?;
    let offset = request.offset;
    Ok(match read {
        Decided::Done((file, data)) => {
            let read = u64::try_from(data.len()).unwrap_or(u64::MAX);
            // Bytes that end before their file says they do end all the same.
            let more = read > 0 && offset.saturating_add(read) < file.bytes;
            json!({
                "schemaVersion": 1,
                "file": file,
                "data": STANDARD.encode(&data),
                "more": more,
            })
        }
        Decided::Refused(refusal) => json!({ "schemaVersion": 1, "refused": refusal }),
        Decided::RefusedAtHome(refusal) => {
            json!({ "schemaVersion": 1, "refusedAtHome": refusal })
        }
    })
}

/// Where an agent's file for its person goes, and from whom: the agent
/// this backend finds for `claim`, as it finds a notice's sender, in its
/// direct conversation with the person, opened first if it must be.
async fn to_person(
    state: &ServiceState,
    opened: &Opened,
    home: &HomeId,
    claim: Option<&CallerAgentClaimV1>,
) -> Result<Decided<(Who, ResourceId)>, BackendDispatchError> {
    let sender = match claim {
        Some(claim) if claim.is_valid() => super::notices::resolve(state, claim).await,
        _ => None,
    };
    let agent = sender
        .as_ref()
        .and_then(|sender| AgentRef::new(sender.agent_id.as_str()).ok());
    let (Some(sender), Some(agent)) = (sender, agent) else {
        return Err(BackendDispatchError::terminal("team_agent_unknown"));
    };
    // Its notice would not be taken now: neither are its files.
    let notices = &state.phone_hub.notices;
    if !notices
        .sender_wait(sender.agent_id.as_str(), Instant::now())
        .is_zero()
    {
        return Err(BackendDispatchError::terminal("team_upload_rate_limited"));
    }
    let direct = opened
        .open_with(home, agent.clone(), sender.name)
        .await
        .map_err(personal_error)?;
    Ok(match direct {
        Decided::Done((conversation, _)) => Decided::Done((Who::Agent(agent), conversation)),
        Decided::Refused(refusal) => Decided::Refused(refusal),
        Decided::RefusedAtHome(refusal) => Decided::RefusedAtHome(refusal),
    })
}

/// Whether `text` is a SHA-256 as the core writes one: 64 lowercase hex
/// digits.
fn sha256(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn upload_error(error: UploadError) -> BackendDispatchError {
    let code = match error {
        UploadError::TooMany => "team_upload_busy",
        // The upload is gone: it ended, or waited a minute after its last
        // part. Its client begins again (the app's `upload_lost`).
        UploadError::Unknown => "team_upload_lost",
        // A part out of order, or bytes that are not what the beginning
        // said, is a request as invalid as a part that is not base64.
        UploadError::BadPart | UploadError::Mismatch => "team_request_invalid",
        UploadError::Store(error) => {
            return BackendDispatchError::from(format!("team_storage_failed: {error}"));
        }
        UploadError::Workspace(error) => return personal_error(error),
    };
    BackendDispatchError::terminal(code)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Begin {
    schema_version: u16,
    #[serde(rename = "do")]
    _step: String,
    #[serde(default)]
    conversation: Option<ResourceId>,
    name: String,
    client_id: ClientId,
    bytes: u64,
    sha256: String,
    #[serde(default)]
    agent: Option<CallerAgentClaimV1>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Part {
    schema_version: u16,
    #[serde(rename = "do")]
    _step: String,
    upload: String,
    offset: u64,
    data: String,
}

/// An end, or a cancel: either names only the upload.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct End {
    schema_version: u16,
    #[serde(rename = "do")]
    _step: String,
    upload: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FileRequest {
    schema_version: u16,
    conversation: ResourceId,
    seq: u64,
    attachment: AttachmentId,
    #[serde(default)]
    offset: u64,
    limit: usize,
    #[serde(default)]
    agent: Option<CallerAgentClaimV1>,
}

impl Versioned for Begin {
    fn schema_version(&self) -> u16 {
        self.schema_version
    }
}

impl Versioned for Part {
    fn schema_version(&self) -> u16 {
        self.schema_version
    }
}

impl Versioned for End {
    fn schema_version(&self) -> u16 {
        self.schema_version
    }
}

impl Versioned for FileRequest {
    fn schema_version(&self) -> u16 {
        self.schema_version
    }
}
