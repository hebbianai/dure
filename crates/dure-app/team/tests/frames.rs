//! The frames of a session, as the vectors in `testdata/frames-v1.json`
//! write them: what each side reads, and the exact bytes this build writes.

use dure_team::frame::{Cursor, FromHost, MAX_CURSOR_BYTES, ToHost};
use dure_team::host::{Command, Query, Reply};
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
struct Vectors {
    frames: Vec<Written>,
    read: Vec<ReadAs>,
    unknown: Vec<Case>,
    #[serde(rename = "notFrames")]
    not_frames: Vec<Case>,
}

#[derive(Deserialize)]
struct Written {
    name: String,
    side: Side,
    is: String,
    text: String,
}

#[derive(Deserialize)]
struct ReadAs {
    name: String,
    side: Side,
    /// Read as this frame's core document, where it has one.
    #[serde(default)]
    is: String,
    text: String,
    #[serde(rename = "as")]
    read_as: String,
}

#[derive(Deserialize)]
struct Case {
    name: String,
    side: Side,
    text: String,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Side {
    Device,
    Host,
}

fn vectors() -> Vectors {
    serde_json::from_str(include_str!("../testdata/frames-v1.json")).expect("the vectors read")
}

/// A frame as the side that reads it reads it, with the core's type where
/// the frame carries one that has a written form.
enum Read {
    Query(ToHost<Query>),
    Command(ToHost<Command>),
    Device(ToHost<Value>),
    Reply(FromHost<Reply, Value>),
    Host(FromHost<Value, Value>),
}

impl Read {
    fn new(side: Side, is: &str, text: &str) -> serde_json::Result<Self> {
        Ok(match (side, is) {
            (Side::Device, "query") => Self::Query(serde_json::from_str(text)?),
            (Side::Device, "command") => Self::Command(serde_json::from_str(text)?),
            (Side::Device, _) => Self::Device(serde_json::from_str(text)?),
            (Side::Host, "reply") => Self::Reply(serde_json::from_str(text)?),
            (Side::Host, _) => Self::Host(serde_json::from_str(text)?),
        })
    }

    fn is(&self) -> &'static str {
        match self {
            Self::Query(frame) => to_host(frame),
            Self::Command(frame) => to_host(frame),
            Self::Device(frame) => to_host(frame),
            Self::Reply(frame) => from_host(frame),
            Self::Host(frame) => from_host(frame),
        }
    }

    fn written(&self) -> serde_json::Result<String> {
        match self {
            Self::Query(frame) => serde_json::to_string(frame),
            Self::Command(frame) => serde_json::to_string(frame),
            Self::Device(frame) => serde_json::to_string(frame),
            Self::Reply(frame) => serde_json::to_string(frame),
            Self::Host(frame) => serde_json::to_string(frame),
        }
    }
}

fn to_host<D>(frame: &ToHost<D>) -> &'static str {
    match frame {
        ToHost::Query { .. } => "query",
        ToHost::Command { .. } => "command",
        ToHost::Attestation(_) => "attestation",
        ToHost::Watch { .. } => "watch",
        ToHost::Ping => "ping",
        ToHost::Unknown => "unknown",
    }
}

fn from_host<D, R>(frame: &FromHost<D, R>) -> &'static str {
    match frame {
        FromHost::Open { .. } => "open",
        FromHost::Refused { .. } => "refused",
        FromHost::Answer { .. } => "answer",
        FromHost::Reply { .. } => "reply",
        FromHost::Watched { .. } => "watched",
        FromHost::Quiet { .. } => "quiet",
        FromHost::Unknown => "unknown",
    }
}

#[test]
fn every_frame_reads_as_itself_and_is_written_byte_for_byte() {
    for case in vectors().frames {
        let read = Read::new(case.side, &case.is, &case.text)
            .unwrap_or_else(|error| panic!("{}: {error}", case.name));
        assert_eq!(read.is(), case.is, "{}", case.name);
        assert_eq!(read.written().expect("writes"), case.text, "{}", case.name);
    }
}

#[test]
fn a_frame_is_read_as_the_vectors_say() {
    for case in vectors().read {
        let read = Read::new(case.side, &case.is, &case.text)
            .unwrap_or_else(|error| panic!("{}: {error}", case.name));
        assert_eq!(
            read.written().expect("writes"),
            case.read_as,
            "{}",
            case.name
        );
    }
}

#[test]
fn a_frame_this_build_does_not_know_is_read_as_unknown_and_never_written() {
    for case in vectors().unknown {
        let read = Read::new(case.side, "", &case.text)
            .unwrap_or_else(|error| panic!("{}: {error}", case.name));
        assert_eq!(read.is(), "unknown", "{}", case.name);
        assert!(read.written().is_err(), "{}", case.name);
    }
}

#[test]
fn what_is_no_frame_is_not_read() {
    for case in vectors().not_frames {
        assert!(
            Read::new(case.side, "", &case.text).is_err(),
            "{}",
            case.name
        );
    }
}

#[test]
fn a_cursor_holds_at_most_its_bound() {
    let longest = "c".repeat(MAX_CURSOR_BYTES);
    assert!(Cursor::new(longest.as_str()).is_ok());
    assert!(Cursor::new(format!("{longest}c")).is_err());
    assert!(Cursor::new("").is_err());

    let over = format!(r#"{{"frame":"quiet","cursor":"{longest}c"}}"#);
    assert!(serde_json::from_str::<FromHost<Value, Value>>(&over).is_err());
    let watch = format!(r#"{{"frame":"watch","cursor":"{longest}c"}}"#);
    assert!(serde_json::from_str::<ToHost<Value>>(&watch).is_err());
}

#[test]
fn a_cursor_is_never_printed() {
    let cursor = Cursor::new("sealed-place").expect("a cursor");
    assert!(!format!("{cursor:?}").contains("sealed-place"));
}

#[test]
fn a_question_and_a_change_carry_the_cores_documents() {
    let frames = vectors().frames;
    let text = |is: &str| {
        frames
            .iter()
            .find(|case| case.is == is)
            .map(|case| case.text.as_str())
            .expect("a vector")
    };
    let query: ToHost<Query> = serde_json::from_str(text("query")).expect("reads");
    assert!(matches!(
        query,
        ToHost::Query { document: Query::Timeline { limit: 50, .. }, ref requires }
            if requires == &["conversations.read.v1"]
    ));
    let command: ToHost<Command> = serde_json::from_str(text("command")).expect("reads");
    assert!(matches!(
        command,
        ToHost::Command {
            document: Command::Post {
                thread: Some(4),
                ..
            },
            ..
        }
    ));
    let reply: FromHost<Reply, Value> = serde_json::from_str(text("reply")).expect("reads");
    assert_eq!(
        reply,
        FromHost::Reply {
            document: Reply::Done
        }
    );
}
