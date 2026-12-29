use super::*;

pub(super) struct Open;

impl Meter for Open {
    fn level(&self) -> f32 {
        0.5
    }
    fn ended(&self) -> Option<Ended> {
        None
    }
}

#[test]
fn a_turn_can_be_stopped_while_its_microphone_opens_and_then_never_listens() {
    let mut turns = Turns::default();
    let stop = turns
        .begin("main", 7, WhisperModel::LargeV3TurboQ5)
        .expect("the first turn");
    assert!(turns.stop(|turn| turn.window == "main"));
    assert!(stop.stopped());
    assert!(!turns.listen(7, Arc::new(Open)));
    // Its late calls do nothing to the next one.
    let next = turns
        .begin("quick", 8, WhisperModel::LargeV3TurboQ5)
        .expect("a turn after it");
    turns.end(7);
    assert!(!turns.stop(|turn| turn.id == 7));
    assert!(turns.read(7).is_none());
    assert!(turns.listen(8, Arc::new(Open)));
    assert!(!next.stopped());
}

#[test]
fn what_was_said_is_read_for_a_box_that_has_gone_and_before_another_turn() {
    let mut turns = Turns::default();
    let stop = turns
        .begin("quick", 7, WhisperModel::LargeV3TurboQ5)
        .expect("the first turn");
    assert!(turns.read(7).is_none());
    assert!(turns.listen(7, Arc::new(Open)));
    assert!(turns.read(7).is_some());
    assert!(!turns.stop(|turn| turn.window == "quick"));
    assert!(!stop.stopped());
    assert!(turns
        .begin("main", 8, WhisperModel::LargeV3TurboQ5)
        .is_none());
    turns.end(7);
    assert!(turns
        .begin("main", 8, WhisperModel::LargeV3TurboQ5)
        .is_some());
}

#[test]
fn the_person_can_end_a_turn_while_its_words_are_read() {
    let mut turns = Turns::default();
    let stop = turns
        .begin("main", 7, WhisperModel::LargeV3TurboQ5)
        .expect("the first turn");
    assert!(turns.listen(7, Arc::new(Open)));
    assert!(turns.read(7).is_some());
    assert!(!turns.cancel(8));
    assert!(!stop.stopped());
    assert!(turns.cancel(7));
    assert!(stop.stopped());
    assert!(turns
        .begin("main", 8, WhisperModel::LargeV3TurboQ5)
        .is_some());
}

/// Serves `body` once on a local port and gives the port.
fn serve(status: u16, body: Vec<u8>) -> u16 {
    let server = tiny_http::Server::http("127.0.0.1:0").expect("bind a local port");
    let port = server.server_addr().to_ip().expect("an IP address").port();
    std::thread::spawn(move || {
        if let Ok(request) = server.recv() {
            let response = tiny_http::Response::from_data(body).with_status_code(status);
            let _ = request.respond(response);
        }
    });
    port
}

/// What `Https` does once a connection stands, without the TLS a local
/// server doesn't have.
fn fetch_locally(
    port: u16,
    sink: &mut dyn FnMut(&[u8]) -> Result<(), DictationError>,
) -> Result<(), DictationError> {
    let client = client().build().expect("a client");
    let stop = Stop::default();
    let notify = tokio::sync::Notify::new();
    receive(
        &client,
        &format!("http://127.0.0.1:{port}/model.bin"),
        &stop,
        &notify,
        sink,
    )
}

#[test]
fn a_models_file_arrives_whole_and_in_order() {
    let body: Vec<u8> = (0..600_000u32).map(|i| (i % 251) as u8).collect();
    let port = serve(200, body.clone());
    let mut received = Vec::new();
    fetch_locally(port, &mut |chunk| {
        received.extend_from_slice(chunk);
        Ok(())
    })
    .expect("the file is fetched");
    assert_eq!(received, body);
}

#[test]
fn a_refusing_server_and_a_refusing_sink_both_stop_the_fetch() {
    let port = serve(404, b"gone".to_vec());
    let refused = fetch_locally(port, &mut |_| Ok(()));
    assert!(
        matches!(refused, Err(DictationError::ModelDownloadFailed(_))),
        "{refused:?}"
    );

    let port = serve(200, vec![7; 1024]);
    let stopped = fetch_locally(port, &mut |_| Err(DictationError::ModelCorrupt));
    assert_eq!(stopped, Err(DictationError::ModelCorrupt));
}

#[test]
fn only_success_not_allowed_and_missing_count_as_a_permission_answer() {
    assert!(permission_answered(&Ok(())));
    assert!(permission_answered(&Err(
        DictationError::MicrophoneNotAllowed.code().to_owned()
    )));
    assert!(permission_answered(&Err(DictationError::MicrophoneMissing
        .code()
        .to_owned())));
    for code in [
        DictationError::NotRecording.code(),
        DictationError::AlreadyRecording.code(),
        DictationError::MicrophoneUnavailable("timeout".into()).code(),
        DictationError::ModelMissing.code(),
    ] {
        assert!(!permission_answered(&Err(code.to_owned())), "{code}");
    }
}

#[test]
fn a_model_is_never_fetched_over_plain_http() {
    let port = serve(200, vec![7; 1024]);
    let https = Https {
        stop: Arc::new(Stop::default()),
        cancel_notify: Arc::new(tokio::sync::Notify::new()),
    };
    let refused = https.fetch(&format!("http://127.0.0.1:{port}/model.bin"), &mut |_| {
        panic!("nothing may arrive")
    });
    assert!(
        matches!(refused, Err(DictationError::ModelDownloadFailed(_))),
        "{refused:?}"
    );
}

#[test]
fn cancelling_a_stalled_fetch_stops_promptly_without_waiting_for_read_timeout() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind a local port");
    let port = listener.local_addr().unwrap().port();
    // Accept the connection and never send a response so the fetch blocks.
    let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
    std::thread::spawn(move || {
        if let Ok((_stream, _)) = listener.accept() {
            let _ = done_rx.recv_timeout(Duration::from_secs(5));
        }
    });

    let stop = Arc::new(Stop::default());
    let notify = Arc::new(tokio::sync::Notify::new());
    let stop_trigger = Arc::clone(&stop);
    let notify_trigger = Arc::clone(&notify);
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        stop_trigger.stop();
        notify_trigger.notify_waiters();
    });

    let started = Instant::now();
    let client = client().build().expect("a client");
    let result = receive(
        &client,
        &format!("http://127.0.0.1:{port}/model.bin"),
        &stop,
        &notify,
        &mut |_| Ok(()),
    );
    let _ = done_tx.send(());
    assert_eq!(result, Err(DictationError::ModelDownloadCancelled));
    assert!(started.elapsed() < Duration::from_secs(2));
}
