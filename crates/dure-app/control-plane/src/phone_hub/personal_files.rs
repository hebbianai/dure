//! Files in the personal workspace (#2651), over the same link as its other
//! operations, each request well under the link's 256 KiB:
//!
//! - `team.personal_upload`, in three steps:
//!   - `{"do":"begin","conversation","name","clientId","bytes","sha256"}`,
//!     with `agent` as for a command, answers `{"upload"}`;
//!   - `{"do":"part","upload","offset","data"}` brings the next at most
//!     128 KiB, in base64 and in order, and answers `{"received"}`;
//!   - `{"do":"end","upload"}` answers the core's `uploaded` reply with the
//!     file's id, or its refusal. Its bytes are kept with it, or go.
//! - `team.personal_file`: `{"conversation","seq","attachment","offset",
//!   "limit"}` answers `{"file","data","more"}`: the file as the message
//!   carries it, at most 128 KiB of its bytes from `offset` in base64, and
//!   whether more follow. The rules are asked first, as for any read.
//!
//! A file's media type is what its bytes say, never what its sender wrote.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use dure_team::id::{AttachmentId, ClientId, ResourceId};
use serde::Deserialize;
use serde_json::{Value, json};

use super::personal_ops::{Versioned, decided, opened, parse, personal_error, who};
use crate::caller_agent_claim::CallerAgentClaimV1;
use crate::team::{Beginning, Decided, MOST_READ_BYTES, PersonalWorkspace, UploadError};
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
            let beginning = Beginning {
                who: who(state, request.agent.as_ref()).await?,
                conversation: request.conversation,
                name: request.name,
                client_id: request.client_id,
                bytes: request.bytes,
                sha256: request.sha256,
            };
            let upload = opened.begin_upload(beginning).map_err(upload_error)?;
            Ok(json!({ "schemaVersion": 1, "upload": upload }))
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
    let read = opened
        .read_file(
            &home,
            who,
            request.conversation,
            request.seq,
            request.attachment,
            request.offset,
            request.limit.min(MOST_READ_BYTES),
        )
        .await
        .map_err(personal_error)?;
    let offset = request.offset;
    Ok(match read {
        Decided::Done((file, data)) => {
            let read = u64::try_from(data.len()).unwrap_or(u64::MAX);
            let more = offset.saturating_add(read) < file.bytes;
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
        UploadError::TooLarge => "team_upload_too_large",
        UploadError::Unreadable => "team_upload_unreadable",
        UploadError::Unknown => "team_upload_unknown",
        UploadError::BadPart => "team_upload_part_invalid",
        UploadError::Mismatch => "team_upload_mismatch",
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
    conversation: ResourceId,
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
