//! Following the transcript (`conversation_follow`, #2006), served by the
//! real gateway binary for a real managed Host: request 12 names where its
//! read ended, and request 16 streams what is appended after it while the
//! agent works, then ends on its own once the turn is over.

use super::*;

/// One gateway process serving a followed transcript: its documents as they
/// arrive, and the process, which ends when the stream does.
struct Followed {
    child: Child,
    documents: mpsc::Receiver<serde_json::Value>,
}

impl Followed {
    /// The next document within `within`; `None` once the stream ended.
    fn next(&self, within: Duration) -> Option<serde_json::Value> {
        match self.documents.recv_timeout(within) {
            Ok(document) => Some(document),
            Err(mpsc::RecvTimeoutError::Disconnected) => None,
            Err(mpsc::RecvTimeoutError::Timeout) => panic!("no document within {within:?}"),
        }
    }

    /// The process ended by itself within `within`, successfully.
    fn ends_within(mut self, within: Duration) {
        let deadline = Instant::now() + within;
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                assert!(status.success(), "the gateway failed: {status}");
                return;
            }
            assert!(Instant::now() < deadline, "the stream outlived {within:?}");
            thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Followed {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl AgentFixture {
    /// Ask the gateway to follow the transcript from `after`, as a phone
    /// over SSH does: the request whole, then the write side closed.
    fn follow_for(&self, fence: &SessionFence, after: Option<&serde_json::Value>) -> Followed {
        let mut question = serde_json::json!({ "expected_fence": fence, "limit": 50 });
        if let Some(after) = after {
            question["after"] = after.clone();
        }
        let home = self.home();
        let mut command = Command::new(env!("CARGO_BIN_EXE_hmux"));
        command
            .arg("--discovery-root")
            .arg(&self.discovery_root)
            .args(["mobile-gateway", "--role", "controller"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for (key, value) in self.environment(&home) {
            command.env(key, value);
        }
        let mut child = command.spawn().unwrap();
        let payload = serde_json::to_vec(&serde_json::json!({
            "gateway_request_version": 16,
            "request": { "conversation_follow": question },
        }))
        .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin
            .write_all(&u32::try_from(payload.len()).unwrap().to_be_bytes())
            .and_then(|()| stdin.write_all(&payload))
            .unwrap();
        drop(stdin);
        let mut stdout = child.stdout.take().unwrap();
        let (sender, documents) = mpsc::channel();
        thread::spawn(move || {
            let mut prefix = [0_u8; 4];
            while stdout.read_exact(&mut prefix).is_ok() {
                let mut payload = vec![0_u8; u32::from_be_bytes(prefix) as usize];
                if stdout.read_exact(&mut payload).is_err() {
                    return;
                }
                let document = serde_json::from_slice(&payload).unwrap();
                if sender.send(document).is_err() {
                    return;
                }
            }
        });
        Followed { child, documents }
    }
}

/// A working agent's read after the cursor it was given takes only what the
/// provider appended since, as the desktop hub answers.
#[test]
fn a_working_agents_read_after_its_cursor_takes_only_what_was_appended() {
    let fixture = AgentFixture::start();
    fixture.report(AgentRuntimeActivity::Working, false);
    let first = fixture.ask(None);
    assert_eq!(texts(&first), ["Fix the build", "Done."]);

    fixture.append_records(&[agent_record("Halfway there.")]);
    let appended = fixture.ask(Some(&first["cursor"]));
    assert_eq!(appended["outcome"], "appended", "{appended}");
    assert_eq!(texts(&appended), ["Halfway there."]);
    assert!(
        appended["cursor"]["transcript"]["offset"].as_u64()
            > first["cursor"]["transcript"]["offset"].as_u64()
    );
}

/// One stream for the turn: it resumes from the phone's cursor, carries each
/// append as it is written, answers the turn's end whole, and then ends by
/// itself within one quiet interval, without the phone letting go.
#[test]
fn a_followed_transcript_streams_each_append_and_ends_after_the_turn() {
    let fixture = AgentFixture::start();
    fixture.report(AgentRuntimeActivity::Working, false);
    let first = fixture.ask(None);
    let followed = fixture.follow_for(&fixture.fence(), Some(&first["cursor"]));

    let watching = followed.next(Duration::from_secs(10)).unwrap();
    assert_eq!(watching["signal"], "watching", "{watching}");
    assert_eq!(watching["answer"]["outcome"], "unchanged", "{watching}");

    for text in ["Reading the logs.", "The linker flag was missing."] {
        fixture.append_records(&[agent_record(text)]);
        let changed = followed.next(Duration::from_secs(10)).unwrap();
        assert_eq!(changed["signal"], "changed", "{changed}");
        assert_eq!(changed["answer"]["outcome"], "appended", "{changed}");
        assert_eq!(texts(&changed["answer"]), [text]);
    }

    fixture.report(AgentRuntimeActivity::Waiting, true);
    // The next quiet tick finds the turn over: it answers that, whole.
    let last = followed.next(Duration::from_secs(15)).unwrap();
    assert_eq!(last["signal"], "changed", "{last}");
    assert_eq!(last["answer"]["outcome"], "transcript", "{last}");
    assert_eq!(
        texts(&last["answer"]),
        [
            "Fix the build",
            "Done.",
            "Reading the logs.",
            "The linker flag was missing."
        ]
    );
    assert_eq!(followed.next(Duration::from_secs(5)), None);
    followed.ends_within(Duration::from_secs(5));
}

/// A process that is not the one the phone listed is refused on the stream,
/// which then ends.
#[test]
fn a_followed_transcript_of_a_moved_process_is_refused_and_ends() {
    let fixture = AgentFixture::start();
    let mut moved = fixture.fence();
    moved.terminal_epoch = "a-replaced-provider-process".into();
    let followed = fixture.follow_for(&moved, None);
    let refused = followed.next(Duration::from_secs(10)).unwrap();
    assert_eq!(refused["signal"], "refused", "{refused}");
    assert_eq!(refused["answer"]["code"], "identity_changed", "{refused}");
    assert_eq!(followed.next(Duration::from_secs(5)), None);
    followed.ends_within(Duration::from_secs(5));
}
