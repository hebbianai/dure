//! What a Host that is Ready and does not answer costs Codex and the person
//! (#3588). The reports take real time: they run a program and wait on a
//! socket, which no paused clock covers.
use super::tests::managed_lifecycle;
use super::*;
use crate::late_host::{Answer, Fixture};

const STEP: Duration = Duration::from_secs(3);
const TURN: &str = "turn-1";

/// A driver of `host` whose Codex is in a conversation, on connection 1.
fn in_conversation(host: &Fixture) -> ManagedLifecycle {
    let rollout = host.path().join("rollout.jsonl");
    fs::write(&rollout, "").unwrap();
    let mut lifecycle = managed_lifecycle(host.path(), None);
    lifecycle.reporter =
        reporter(&host.runtime(), host.path()).with_discovery_root(host.path().join("discovery"));
    lifecycle.request = ManagedAttachRequest::new("session-1", "workspace-1").unwrap();
    lifecycle.fence = host.fence();
    let start = json!({"id": 1, "method": "thread/start", "params": {}});
    lifecycle.projection.client(1, &start).unwrap();
    let started = json!({"id": 1, "result": {"thread":
        {"id": "thread-main", "path": rollout, "status": {"type": "idle"}}}});
    lifecycle
        .projection
        .provider(1, &started, &lifecycle.fence)
        .unwrap();
    lifecycle
}

fn turn(method: &str, id: &str, status: &str) -> Value {
    json!({"method": method, "params":
        {"threadId": "thread-main", "turn": {"id": id, "status": status}}})
}

fn status(flags: &[&str]) -> Value {
    json!({"method": "thread/status/changed", "params":
        {"threadId": "thread-main", "status": {"type": "active", "activeFlags": flags}}})
}

fn text(message: &Value) -> Message {
    Message::Text(message.to_string().into())
}

async fn next(socket: &mut Socket) -> Value {
    message_json(socket.next().await.unwrap().unwrap()).unwrap()
}

/// The driver's ends of a connection to Codex's server and to its TUI, and
/// the ends those two hold.
async fn sockets(directory: &Path) -> ((Socket, Socket), (Socket, Socket)) {
    let pair = async |name: &str| {
        let path = directory.join(name);
        let listener = bind_endpoint(&path).unwrap();
        let accepted = async {
            let (stream, _) = listener.accept().await.unwrap();
            accept_async_with_config(stream, Some(websocket_configuration()))
                .await
                .unwrap()
        };
        let (opened, accepted) = tokio::join!(open_upstream(&path), accepted);
        (opened.unwrap(), accepted)
    };
    let (upstream, codex) = pair("codex.sock").await;
    let (tui, downstream) = pair("tui.sock").await;
    ((upstream, downstream), (codex, tui))
}

/// Each of the five cost 3 s before #3588, and up to 20 s after its first
/// round. Only the first one does now.
#[tokio::test]
async fn a_silent_host_holds_five_events_and_an_interrupt_back_for_one_report() {
    let host = Fixture::new();
    let _host = host.host(vec![Answer::LeavesHello; 9]);
    let lifecycle = Mutex::new(in_conversation(&host));
    let ((upstream, downstream), (mut codex, mut tui)) = sockets(host.path()).await;
    let events = [
        turn("turn/started", TURN, "inProgress"),
        status(&["waitingOnApproval"]),
        status(&[]),
        status(&["waitingOnUserInput"]),
        status(&[]),
    ];
    let interrupt = json!({"id": 9, "method": "turn/interrupt", "params":
        {"threadId": "thread-main", "turnId": TURN}});
    let started = Instant::now();

    let person = async {
        for event in &events {
            codex.send(text(event)).await.unwrap();
        }
        tui.send(text(&interrupt)).await.unwrap();
        let interrupted = async {
            // Recovery may ask Codex for its state meanwhile.
            while next(&mut codex).await != interrupt {}
            started.elapsed()
        };
        let shown = async {
            for event in &events {
                assert_eq!(next(&mut tui).await, *event);
            }
            started.elapsed()
        };
        tokio::join!(interrupted, shown)
    };
    let (interrupted, shown) = tokio::select! {
        ended = relay(upstream, downstream, 1, &lifecycle) => panic!("the relay ended: {ended:?}"),
        waited = person => waited,
    };

    // One report costs one step. A second one would reach the limit.
    let limit = STEP * 2;
    assert!(interrupted < limit, "interrupt after {interrupted:?}");
    assert!(shown < limit, "events shown after {shown:?}");
}

#[tokio::test]
async fn a_host_that_answers_during_recovery_hears_the_missed_turn_once_and_first() {
    let host = Fixture::new();
    let served = host.host(vec![
        Answer::LeavesHello,
        Answer::AppliesReport,
        Answer::AppliesReport,
    ]);
    let lifecycle = Mutex::new(in_conversation(&host));
    let ((upstream, downstream), (mut codex, mut tui)) = sockets(host.path()).await;
    let ended = turn("turn/completed", TURN, "completed");
    let later = turn("turn/started", "turn-2", "inProgress");

    let person = async {
        let started = turn("turn/started", TURN, "inProgress");
        codex.send(text(&started)).await.unwrap();
        codex.send(text(&ended)).await.unwrap();
        assert_eq!(next(&mut tui).await, started);
        assert_eq!(next(&mut tui).await, ended);
        let read = next(&mut codex).await;
        assert_eq!(read["method"], "thread/read");
        let state = json!({"id": read["id"], "result":
            {"thread": {"id": "thread-main", "status": {"type": "idle"}}}});
        codex.send(text(&state)).await.unwrap();
        codex.send(text(&later)).await.unwrap();
        // The driver asked for that state, so the TUI does not see it.
        assert_eq!(next(&mut tui).await, later);
    };
    let person = tokio::time::timeout(STEP * 10, person);
    tokio::select! {
        ended = relay(upstream, downstream, 1, &lifecycle) => panic!("the relay ended: {ended:?}"),
        told = person => told.expect("recovery asks Codex for its state and tells the Host"),
    }

    assert!(lifecycle.lock().await.recovery.is_none());
    assert_eq!(host.broker_runs(), 3);
    let served = tokio::task::spawn_blocking(|| served.join().unwrap())
        .await
        .unwrap();
    let heard: Vec<_> = served
        .iter()
        .flat_map(|connection| &connection.delivered)
        .map(|report| (report.activity, report.turn_completion_id.as_deref()))
        .collect();
    assert_eq!(
        heard,
        [
            (hmux_client::AgentRuntimeActivity::Waiting, Some(TURN)),
            (hmux_client::AgentRuntimeActivity::Working, None),
        ]
    );
}

/// An event that is the try once one is due repairs the Host's state, so what
/// Codex answers to an earlier question of the driver has nothing left to say.
#[tokio::test]
async fn an_event_that_reached_the_host_leaves_recovery_nothing_to_repeat() {
    let host = Fixture::new();
    let served = host.host(vec![Answer::LeavesHello, Answer::AppliesReport]);
    let mut lifecycle = in_conversation(&host);
    let started = turn("turn/started", TURN, "inProgress");
    lifecycle.provider(1, &started).await.unwrap();
    lifecycle.recovery.as_mut().unwrap().after = Instant::now();
    let read = lifecycle.recover(1).await.unwrap().unwrap();

    let item = json!({"method": "item/started", "params": {"threadId": "thread-main",
        "turnId": TURN, "item": {"id": "item-1", "type": "commandExecution"}}});
    lifecycle.recovery.as_mut().unwrap().after = Instant::now();
    lifecycle.provider(1, &item).await.unwrap();
    assert!(lifecycle.recovery.is_none());

    let state = json!({"id": read["id"], "result":
        {"thread": {"id": "thread-main", "status": {"type": "active", "activeFlags": []}}}});
    lifecycle.provider(1, &state).await.unwrap();
    assert_eq!(host.broker_runs(), 2);
    assert_eq!(served.join().unwrap()[1].reports, 1);
}

/// A tool is refused when the Host does not know of it, and nothing brings a
/// refused call back. So it gets a try even while events leave theirs to
/// recovery.
#[tokio::test]
async fn a_tool_call_during_recovery_still_reaches_a_host_that_answers_again() {
    let host = Fixture::new();
    let served = host.host(vec![Answer::AppliesReport]);
    let mut lifecycle = in_conversation(&host);
    lifecycle.recovery = Some(Recovery {
        after: Instant::now() + Duration::from_secs(60),
        delay: Duration::from_secs(5),
    });

    let started = turn("turn/started", TURN, "inProgress");
    lifecycle.provider(1, &started).await.unwrap();
    assert_eq!(host.broker_runs(), 0);
    let tool = json!({"id": 5, "method": "mcpServer/tool/call",
        "params": {"threadId": "thread-main"}});
    assert!(lifecycle.client(1, &tool).await.unwrap());

    assert!(lifecycle.recovery.is_none());
    assert_eq!(host.broker_runs(), 1);
    assert_eq!(served.join().unwrap()[0].reports, 1);
}
