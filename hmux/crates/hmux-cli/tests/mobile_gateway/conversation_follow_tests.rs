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

#[test]
fn a_follow_resumes_through_a_split_record() {
    let fixture = AgentFixture::start();
    fixture.report(AgentRuntimeActivity::Working, false);
    let first = fixture.ask(None);
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(fixture.transcript_path())
        .unwrap();
    let line = agent_record("Reading the logs.").to_string();
    let (head, tail) = line.split_at(line.len() / 2);
    // The first answer on a new stream reads the file as it stands. Hold
    // each write there until that answer, even the one missing only LF.
    let mut streams = Vec::new();
    for part in [head, tail] {
        file.write_all(part.as_bytes()).unwrap();
        let stream = fixture.follow_for(&fixture.fence(), Some(&first["cursor"]));
        let watching = stream.next(Duration::from_secs(10)).unwrap();
        assert_eq!(watching["signal"], "watching");
        assert_eq!(watching["answer"]["outcome"], "unchanged", "{watching}");
        assert_eq!(watching["answer"]["cursor"], first["cursor"]);
        assert!(texts(&watching["answer"]).is_empty());
        streams.push(stream);
    }
    writeln!(file).unwrap();
    for stream in streams {
        let next = stream.next(Duration::from_secs(10)).unwrap();
        assert_eq!(next["signal"], "changed");
        assert_eq!(next["answer"]["outcome"], "appended", "{next}");
        assert_eq!(texts(&next["answer"]), ["Reading the logs."]);
        assert_eq!(
            next["answer"]["cursor"]["transcript"]["offset"],
            file.metadata().unwrap().len()
        );
    }
}

#[test]
fn a_follow_reads_a_replacement_whole_then_only_what_finishes() {
    let fixture = AgentFixture::start();
    fixture.report(AgentRuntimeActivity::Working, false);
    let first = fixture.ask(None);
    let path = fixture.transcript_path();
    let replacement = path.with_extension("new");
    let prefix = format!("{}\n", agent_record("Restarted."));
    std::fs::write(&replacement, format!("{prefix}{}", agent_record("Ready."))).unwrap();
    std::fs::rename(replacement, &path).unwrap();
    let stream = fixture.follow_for(&fixture.fence(), Some(&first["cursor"]));
    let whole = stream.next(Duration::from_secs(10)).unwrap();
    let answer = &whole["answer"];
    assert_eq!(answer["outcome"], "transcript");
    assert_eq!(texts(answer), ["Restarted."]);
    let position = &answer["cursor"]["transcript"];
    assert_ne!(position["file"], first["cursor"]["transcript"]["file"]);
    assert_eq!(position["offset"], prefix.len());

    let mut file = std::fs::OpenOptions::new().append(true).open(path).unwrap();
    writeln!(file).unwrap();
    let next = stream.next(Duration::from_secs(10)).unwrap();
    assert_eq!(next["answer"]["outcome"], "appended", "{next}");
    assert_eq!(texts(&next["answer"]), ["Ready."]);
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
