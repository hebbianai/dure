//! What is kept for the person waits for the app's answer on the connection its
//! request came over (`person_request.rs`).
use dure_backend_client::local_stream::LocalStream;
use dure_backend_client::{APP_ANSWERS_CAPABILITY, MAX_APP_CHECK_BYTES};
use tokio::task::JoinHandle;

use super::*;

const REMOVE: &str = "storage.conversations.remove";
const CAPABILITY: &str = "storage.conversations.remove.v1";

struct Removal {
    fx: ConversationStorageFixture,
    old: PathBuf,
    request: Value,
}

struct Sent {
    app: LocalStream,
    backend: JoinHandle<io::Result<()>>,
}

impl Removal {
    async fn new() -> Self {
        let fx = ConversationStorageFixture::new(true, None).await;
        // Windows doesn't name the process, so there the app has to be signed.
        #[cfg(windows)]
        fx.state
            .storage_inspection
            .set_test_signed_desktop_caller(true);
        fx.seed_alpha_claude("ag-1", "conv-1").await;
        let old = fx.write_alpha_claude("conv-1", 8_192, 20);
        let (_, measured_at) = fx.measure().await;
        let body = alpha_remove_body(measured_at, 1);
        let request = test_request(&fx.state, REMOVE, &[CAPABILITY], body);
        Self { fx, old, request }
    }

    /// The request and, in the same write, what follows it.
    async fn send(&self, request: &Value, ahead: &str) -> Sent {
        let (mut app, backend) = crate::fixture_stream::pair().await;
        let backend = tokio::spawn(handle_connection(
            Arc::clone(&self.fx.state),
            backend.into(),
        ));
        let line = format!("{request}\n{ahead}");
        app.write_all(line.as_bytes()).await.unwrap();
        Sent { app, backend }
    }

    async fn refused(&self, mut sent: Sent, case: &str) -> Value {
        let reply = sent.line().await;
        assert_eq!(
            reply["error"]["code"], "backend_operation_unavailable",
            "{case}: {reply}"
        );
        assert!(self.old.exists(), "{case}");
        reply
    }
}

impl Sent {
    async fn line(&mut self) -> Value {
        let mut line = Vec::new();
        // A backend that closes on what it refused to read resets the
        // connection behind its reply.
        let _ = first_line(&mut self.app, &mut line, 65_536).await;
        serde_json::from_slice(&line).unwrap()
    }

    /// The question, and the app's answer to it.
    async fn asked(&mut self) -> Value {
        let mut asked = self.line().await;
        assert_eq!(asked["kind"], "dure.backend.app_check", "{asked}");
        assert_eq!(asked["value"].as_str().unwrap().len(), 64);
        asked["kind"] = json!("dure.backend.app_answer");
        asked
    }
}

#[tokio::test]
async fn only_the_apps_answer_to_this_request_lets_it_act() {
    let removal = Removal::new().await;
    let request = &removal.request;
    let mut first = removal.send(request, "").await;
    let earlier = first.asked().await;
    drop(first);

    let long = "x".repeat(MAX_APP_CHECK_BYTES);
    let cases: [(&str, &dyn Fn(Value) -> String); 7] = [
        ("the answer to an earlier question", &|_| {
            format!("{earlier}\n")
        }),
        ("another request's ID", &|mut answer| {
            answer["requestId"] = json!("another");
            format!("{answer}\n")
        }),
        ("the question itself", &|mut answer| {
            answer["kind"] = json!("dure.backend.app_check");
            format!("{answer}\n")
        }),
        ("a field it doesn't know", &|mut answer| {
            answer["more"] = json!(1);
            format!("{answer}\n")
        }),
        ("more behind the answer", &|answer| format!("{answer}\nx")),
        ("a line without an end", &|_| long.clone()),
        ("no answer", &|_| String::new()),
    ];
    for (case, given) in cases {
        let mut sent = removal.send(request, "").await;
        let answer = given(sent.asked().await);
        sent.app.write_all(answer.as_bytes()).await.unwrap();
        removal.refused(sent, case).await;
    }

    // Sent ahead, nothing is asked at all.
    let sent = removal.send(request, &format!("{earlier}\n")).await;
    removal.refused(sent, "an answer sent ahead").await;

    let mut sent = removal.send(request, "").await;
    let answer = format!("{}\n", sent.asked().await);
    sent.app.write_all(answer.as_bytes()).await.unwrap();
    let done = sent.line().await;
    assert_eq!(done["result"]["removedConversations"], 1, "{done}");
    assert!(!removal.old.exists());
    sent.backend.await.unwrap().unwrap();
}

#[tokio::test]
async fn an_older_app_reads_what_to_do_and_a_lasting_connection_is_refused() {
    let removal = Removal::new().await;
    let mut older = removal.request.clone();
    older["expected"]["requiredCapabilities"] = json!([CAPABILITY]);
    let reply = removal
        .refused(removal.send(&older, "").await, "an older app")
        .await;
    assert_eq!(reply["error"]["message"], "Update Dure, then try again.");

    let mut lasting = removal.request.clone();
    lasting["connection"] = json!({ "mode": PERSISTENT_CONNECTION_MODE });
    lasting["expected"]["requiredCapabilities"] = json!([
        PERSISTENT_CONNECTION_CAPABILITY,
        CAPABILITY,
        APP_ANSWERS_CAPABILITY
    ]);
    let sent = removal.send(&lasting, "").await;
    removal.refused(sent, "a lasting connection").await;
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn the_program_that_sent_the_request_answers_it() {
    use std::os::fd::AsFd as _;

    let removal = Removal::new().await;
    let mut sent = removal.send(&removal.request, "").await;
    let answer = sent.asked().await.to_string();
    let end = sent.app.as_fd().try_clone_to_owned().unwrap();
    let other = || {
        let mut other = tokio::process::Command::new("/usr/bin/printf");
        other.args(["%s\\n", &answer]);
        other
    };
    // It writes the right answer: only who sends it is wrong.
    let written = other().output().await.unwrap().stdout;
    assert_eq!(written, format!("{answer}\n").into_bytes());
    let mut other = other().stdout(end).spawn().unwrap();
    // Read once the backend is done.
    (&mut sent.backend).await.unwrap().unwrap();
    assert!(other.wait().await.unwrap().success());
    removal.refused(sent, "another program").await;
}
