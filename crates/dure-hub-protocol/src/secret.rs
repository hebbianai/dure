//! One local holder request on a paired connection (#2843). Wait for Ready
//! after the greeting. Both directions use fixed frames so a relay sees the
//! same sizes for an inspection, a give of any length and a take-back.
//!
//! The u32 frame length and both u16 section lengths are big endian. The
//! first half of the body is lengths and JSON metadata, the second is raw
//! UTF-8. Unused bytes must be zero. Replies use just the JSON section.

use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};

const BODY: usize = 8192;
const FRAME: usize = 4 + BODY;
const META: usize = 8;
const VALUE: usize = 4 + BODY / 2;
pub const MAX_VALUE_BYTES: usize = FRAME - VALUE;

/// A draft never crosses this boundary. Only the matching opaque submission
/// ID and card identity come back on success.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Submission {
    pub submission_id: String,
    pub conversation: String,
    pub agent_id: String,
    pub action: Action,
    pub lifetime: Lifetime,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Answer { seq: u64 },
    SendFirst { label: String },
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Lifetime {
    // Empty struct variants enforce deny_unknown_fields on tagged objects.
    // Serde's unit variants discard any fields after the tag.
    Once {},
    Until { deadline_ms: i64 },
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(
    tag = "op",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Header {
    Inspect {
        conversation: String,
        agent_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seq: Option<u64>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        until: bool,
    },
    Notice {},
    Told {
        conversation: String,
        seq: u64,
    },
    Give(Submission),
    TakeBack {
        conversation: String,
        seq: u64,
    },
}

pub enum Request {
    Inspect {
        conversation: String,
        agent_id: String,
        seq: Option<u64>,
        until: bool,
    },
    Notice,
    Told {
        conversation: String,
        seq: u64,
    },
    Give(Submission, SecretValue),
    TakeBack {
        conversation: String,
        seq: u64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    Unsupported,
    PermissionRequired,
    TargetUnavailable,
    InvalidInput,
    SettledCard,
    LabelUnavailable,
    UnsupportedLifetime,
    NoRoom,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Source {
    Computer {},
    Phone { name: String },
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Preview {
    Offer {},
    Asked {
        label: String,
        name: String,
        command: String,
        folder: String,
    },
    Stopped {
        label: String,
    },
    Expired {},
    Held {
        label: String,
        source: Source,
        #[serde(
            rename = "deadlineMs",
            default,
            skip_serializing_if = "Option::is_none"
        )]
        deadline_ms: Option<i64>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        repeated: bool,
    },
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Notice {
    pub conversation: String,
    pub seq: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "result",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Reply {
    Ready {},
    Preview {
        /// Display name of the agent resolved by the local holder.
        agent: String,
        card: Preview,
        until: bool,
        now_ms: i64,
    },
    Accepted {
        submission_id: String,
        conversation: String,
        seq: u64,
    },
    Notice {
        notice: Option<Notice>,
    },
    Told {},
    TakenBack {},
    Refused {
        reason: Refusal,
    },
}

/// A single allocation from the first read, including on truncation and
/// malformed input. No formatting, serialization or cloning. The holder can
/// retain the value by moving this object, without copying the bytes.
pub struct SecretValue {
    bytes: Box<[u8]>,
    len: usize,
}

fn wipe(bytes: &mut [u8]) {
    for byte in bytes {
        // SAFETY: the reference is exclusively held and valid for one byte.
        unsafe { std::ptr::write_volatile(byte, 0) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

impl Drop for SecretValue {
    fn drop(&mut self) {
        wipe(&mut self.bytes);
    }
}

impl SecretValue {
    fn empty() -> Self {
        Self {
            bytes: vec![0; FRAME].into_boxed_slice(),
            len: 0,
        }
    }

    pub fn text(&self) -> &str {
        std::str::from_utf8(&self.bytes[VALUE..VALUE + self.len]).expect("validated UTF-8")
    }

    fn read(input: &mut impl Read, reply: bool) -> Result<Self, ReadError> {
        let mut frame = Self::empty();
        let bytes = &mut frame.bytes;
        input
            .read_exact(&mut bytes[..4])
            .map_err(|_| ReadError::Incomplete)?;
        if bytes[..4] != (BODY as u32).to_be_bytes() {
            return Err(ReadError::Invalid);
        }
        input
            .read_exact(&mut bytes[4..])
            .map_err(|_| ReadError::Incomplete)?;
        frame.len = u16::from_be_bytes([bytes[6], bytes[7]]) as usize;
        if reply && frame.len != 0
            || !reply
                && (frame.len > MAX_VALUE_BYTES
                    || bytes[VALUE + frame.len..].iter().any(|&b| b != 0))
        {
            return Err(ReadError::Invalid);
        }
        Ok(frame)
    }

    fn metadata(&self, end: usize) -> Result<&[u8], ReadError> {
        let n = u16::from_be_bytes([self.bytes[4], self.bytes[5]]) as usize;
        if META + n > end || self.bytes[META + n..end].iter().any(|&b| b != 0) {
            return Err(ReadError::Invalid);
        }
        Ok(&self.bytes[META..META + n])
    }

    fn prepare(&mut self, metadata: &impl Serialize, end: usize) -> Result<(), Refusal> {
        let mut space = &mut self.bytes[META..end];
        serde_json::to_writer(&mut space, metadata).map_err(|_| Refusal::InvalidInput)?;
        let n = end - META - space.len();
        self.bytes[..4].copy_from_slice(&(BODY as u32).to_be_bytes());
        self.bytes[4..6].copy_from_slice(&(n as u16).to_be_bytes());
        self.bytes[6..8].copy_from_slice(&(self.len as u16).to_be_bytes());
        Ok(())
    }

    fn send(&self, out: &mut impl Write) -> io::Result<()> {
        out.write_all(&self.bytes)?;
        out.flush()
    }
}

/// The same allocation travels on at most one in-flight retry.
pub struct Outgoing(SecretValue);

impl Outgoing {
    pub fn new(header: &Header, value: &[u8]) -> Result<Self, Refusal> {
        if !valid(header, value) {
            return Err(Refusal::InvalidInput);
        }
        let mut frame = SecretValue::empty();
        frame.len = value.len();
        frame.prepare(header, VALUE)?;
        frame.bytes[VALUE..VALUE + value.len()].copy_from_slice(value);
        Ok(Self(frame))
    }

    pub fn send(&self, out: &mut impl Write) -> io::Result<()> {
        self.0.send(out)
    }
}

fn id(s: &str) -> bool {
    s.len() <= 128
        && s.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
}

fn line(s: &str) -> bool {
    !s.chars()
        .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
}

fn visible(s: &str) -> bool {
    line(s)
        && !s.chars().any(crate::notice::is_unseen_character)
        && s.chars().any(|c| {
            !c.is_whitespace() && !matches!(c, '\u{fe00}'..='\u{fe0f}' | '\u{e0100}'..='\u{e01ef}')
        })
}

pub fn label_ok(s: &str) -> bool {
    s.chars().count() <= 80 && visible(s)
}

fn field(s: &str, limit: usize) -> bool {
    s.len() <= limit && visible(s)
}

pub fn agent_ok(name: &str) -> bool {
    field(name, 256)
}

pub fn command_ok(name: &str, command: &str, folder: &str) -> bool {
    field(name, 128) && field(command, 1536) && field(folder, 1536)
}

pub fn value_ok(value: &[u8]) -> bool {
    (4..=MAX_VALUE_BYTES).contains(&value.len()) && std::str::from_utf8(value).is_ok_and(line)
}

// Do not truncate the statement of who receives the value or what runs.
// Even when every byte needs JSON escaping, the longest asked card fits:
// 2 * (256 + 80 * 4 + 128 + 1536 + 1536) leaves 636 bytes for the envelope.
fn reply_ok(reply: &Reply) -> bool {
    if let Reply::Notice {
        notice: Some(notice),
    } = reply
    {
        return id(&notice.conversation)
            && notice.seq > 0
            && notice.agent.as_deref().is_none_or(agent_ok);
    }
    let Reply::Preview {
        agent,
        card,
        now_ms,
        until,
    } = reply
    else {
        return true;
    };
    // Leave room for the picker's full week within calendar year 9999.
    (0..=253_402_300_799_999 - 7 * 86_400_000).contains(now_ms)
        && agent_ok(agent)
        && match card {
            Preview::Offer {} => true,
            Preview::Stopped { label } => *until && label_ok(label),
            Preview::Expired {} => *until,
            Preview::Asked {
                label,
                name,
                command,
                folder,
            } => label_ok(label) && command_ok(name, command, folder),
            Preview::Held {
                label,
                source,
                deadline_ms,
                repeated,
            } => {
                label_ok(label)
                    && (!repeated || deadline_ms.is_some())
                    && deadline_ms
                        .is_none_or(|end| *until && (1..=253_402_300_799_999).contains(&end))
                    && match source {
                        Source::Computer {} => true,
                        Source::Phone { name } => field(name, 256),
                    }
            }
        }
}

fn valid(header: &Header, value: &[u8]) -> bool {
    match header {
        Header::Inspect {
            conversation,
            agent_id,
            seq,
            ..
        } => value.is_empty() && id(conversation) && id(agent_id) && *seq != Some(0),
        Header::Notice {} => value.is_empty(),
        Header::Told { conversation, seq } | Header::TakeBack { conversation, seq } => {
            value.is_empty() && id(conversation) && *seq > 0
        }
        Header::Give(give) => {
            id(&give.conversation)
                && id(&give.agent_id)
                && id(&give.submission_id)
                && value_ok(value)
                && match &give.action {
                    Action::Answer { seq } => *seq > 0,
                    Action::SendFirst { label } => label_ok(label) && label.as_bytes() != value,
                }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadError {
    Incomplete,
    Invalid,
}

pub fn read_request(input: &mut impl Read) -> Result<Request, ReadError> {
    let mut frame = SecretValue::read(input, false)?;
    let header = serde_json::from_slice(frame.metadata(VALUE)?).map_err(|_| ReadError::Invalid)?;
    if !valid(&header, &frame.bytes[VALUE..VALUE + frame.len]) {
        return Err(ReadError::Invalid);
    }
    wipe(&mut frame.bytes[..VALUE]);
    Ok(match header {
        Header::Inspect {
            conversation,
            agent_id,
            seq,
            until,
        } => Request::Inspect {
            conversation,
            agent_id,
            seq,
            until,
        },
        Header::Notice {} => Request::Notice,
        Header::Told { conversation, seq } => Request::Told { conversation, seq },
        Header::TakeBack { conversation, seq } => Request::TakeBack { conversation, seq },
        Header::Give(give) => Request::Give(give, frame),
    })
}

pub fn write_reply(out: &mut impl Write, reply: &Reply) -> io::Result<()> {
    let reply = if reply_ok(reply) {
        reply
    } else {
        &Reply::Refused {
            reason: Refusal::TargetUnavailable,
        }
    };
    let mut frame = SecretValue::empty();
    frame
        .prepare(reply, FRAME)
        .map_err(|_| io::ErrorKind::InvalidData)?;
    frame.send(out)
}

pub fn read_reply(input: &mut impl Read) -> Result<Reply, ReadError> {
    let frame = SecretValue::read(input, true)?;
    let reply = serde_json::from_slice(frame.metadata(FRAME)?).map_err(|_| ReadError::Invalid)?;
    if !reply_ok(&reply) {
        return Err(ReadError::Invalid);
    }
    Ok(reply)
}

#[cfg(test)]
mod tests;
