use super::*;
use dure_hub_protocol::catalog_changes::{Mark, assemble};
use dure_hub_protocol::{
    catalog::{CatalogLayout, SessionPlacement},
    frame,
};
use serde_json::{Value, json};
use std::io::{self, Read};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};

/// Count both directions below relay pairing and TLS, starting at connect.
struct Counted(TcpStream, usize);

impl Read for Counted {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let n = self.0.read(bytes)?;
        self.1 += n;
        Ok(n)
    }
}

impl Write for Counted {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let n = self.0.write(bytes)?;
        self.1 += n;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

fn measured(hub: &TestHub, greeting: &[u8]) -> (Value, usize) {
    let socket = TcpStream::connect(hub.relay.endpoint()).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let mut counted = Counted(socket, 0);
    test_phone::pair(&mut counted, &hub.server_id).unwrap();
    let mut tls = test_phone::pinned_over(counted, hub.fingerprint(), rustls::DEFAULT_VERSIONS);
    tls.write_all(greeting).unwrap();
    tls.flush().unwrap();
    hello::read_ack(&mut tls).unwrap();
    let reply = frame::read(&mut tls, frame::MAX_CATALOG_BYTES).unwrap();
    (reply, tls.sock.1)
}

struct Busy(AtomicBool);

impl CatalogSource for Busy {
    fn catalog(&self) -> HubCatalog {
        let mut list = NoSessions.catalog();
        let changed = self.0.load(Ordering::Relaxed);
        for i in 0..80 {
            let mut row = crate::catalog::entry_from(&descriptor(), BOX_ID, "Laptop", None);
            row.session_id = format!("standalone_agent_{i}");
            row.display_title = Some(format!("Check workspace updates for project {i}"));
            row.capabilities = (0..60)
                .map(|n| format!("terminal_capability_name_{n}_v1"))
                .collect();
            row.presentation = Some(serde_json::from_value(json!({
                "projectId":"work", "projectName":"Work", "cwd":format!("/home/me/code/work/agent-{i}"),
                "activityAt":1780000000000_u64, "workingSinceMs":1779999999000_u64,
                "displayState":"working", "detail": if changed && i < 5 { "Running tests" } else { "Reading the workspace" }
            })).unwrap());
            list.sessions.push(row);
        }
        list.layout = Some(CatalogLayout {
            desktop_order: vec!["Engineering".into()],
            placements: (0..500)
                .map(|order| {
                    (
                        format!("standalone_agent_{order}"),
                        SessionPlacement {
                            desktop: "Engineering".into(),
                            project: "Work".into(),
                            order,
                            branch: Some(format!("feature/agent-{order}")),
                        },
                    )
                })
                .collect(),
        });
        list
    }
}

#[test]
fn work_list_changes_over_relay_and_tls() {
    let source = Arc::new(Busy(AtomicBool::new(false)));
    let hub = TestHub::start(|_| HubServices::catalog_only(source.clone()));
    let full = hello::encode_phone_hello_for(hub.token(), HubRequest::Catalog).unwrap();
    let mut mark = None;
    let mut held = None;
    for (label, rows) in [("first", 80), ("unchanged", 0), ("five changed", 5)] {
        source.0.store(rows == 5, Ordering::Relaxed);
        let (before, whole_bytes) = measured(&hub, &full);
        assert!(before.get("changes").is_none());
        assert_eq!(before["sessions"].as_array().unwrap().len(), 80);
        assert_eq!(
            before["layout"]["placements"].as_object().unwrap().len(),
            500
        );
        let greeting = hello::encode_list_changes(hub.token(), mark.as_ref()).unwrap();
        let (after, bytes) = measured(&hub, &greeting);
        println!("{label}: {whole_bytes} -> {bytes} socket bytes");
        assert!(after["now_unix_ms"].is_number());
        assert_eq!(after["sessions"].as_array().unwrap().len(), rows);
        assert_eq!(
            after["changes"]["row_hashes"].as_array().unwrap().len(),
            rows
        );
        if mark.is_some() {
            assert!(after.get("layout").is_none());
            assert!(after["changes"]["base"].as_str() == mark.as_ref().map(|m| m.0.as_str()));
            assert_eq!(after["changes"]["layout"], "same");
            assert_eq!(after["changes"]["rest"], "same");
            assert!(after["changes"].get("order").is_none());
            assert!(bytes * 10 <= whole_bytes);
        } else {
            assert_eq!(after["layout"], before["layout"]);
        }
        let next = assemble(serde_json::from_value(after).unwrap(), held.as_ref()).unwrap();
        let mut expected: HubCatalog = serde_json::from_value(before).unwrap();
        expected.now_unix_ms = next.catalog.now_unix_ms;
        assert_eq!(next.catalog, expected);
        mark = Some(next.mark().unwrap().clone());
        held = Some(next);
    }
}

#[test]
fn only_the_last_four_marks_of_this_phone_on_this_hub_count() {
    let root = Arc::new(tempfile::tempdir().unwrap());
    let start = || TestHub::start_in(root.clone(), |services| services);
    let hub = start();
    let another = hub.registry().register("other".into()).unwrap();
    let ask = |hub: &TestHub, token: &str, mark: Option<&str>| {
        let mark = mark.map(|s| Mark(s.to_owned()));
        let mut tls = hub.send(&hello::encode_list_changes(token, mark.as_ref()).unwrap());
        hello::read_ack(&mut tls).unwrap();
        let reply: Value = frame::read(&mut tls, frame::MAX_CATALOG_BYTES).unwrap();
        (
            reply["changes"]["mark"].as_str().unwrap().to_owned(),
            reply["changes"]["base"].as_str().map(str::to_owned),
        )
    };
    let (first, base) = ask(&hub, hub.token(), None);
    assert!(base.is_none());
    assert!(ask(&hub, &another.token, Some(&first)).1.is_none());
    for _ in 0..5 {
        let whole: Value =
            frame::read(&mut hub.ask(HubRequest::Catalog), frame::MAX_CATALOG_BYTES).unwrap();
        assert!(whole.get("changes").is_none());
    }
    // Lose three answers, then use the oldest of four.
    for _ in 0..4 {
        let (_, base) = ask(&hub, hub.token(), Some(&first));
        assert!(base.as_deref() == Some(first.as_str()));
    }
    let (new, base) = ask(&hub, hub.token(), Some(&first));
    assert!(base.is_none());
    // The host disconnects all of this phone's links on removal. Even
    // reusing its test credential cannot recover the old history.
    hub.link.disconnect_device(hub.phone_id());
    let (new, base) = ask(&hub, hub.token(), Some(&new));
    assert!(base.is_none());
    assert!(ask(&hub, hub.token(), Some("invented")).1.is_none());
    drop(hub);
    let restarted = start();
    assert!(ask(&restarted, restarted.token(), Some(&new)).1.is_none());
}

#[test]
fn duplicated_terminal_keys_get_a_whole_unmarked_answer() {
    struct Duplicate;
    impl CatalogSource for Duplicate {
        fn catalog(&self) -> HubCatalog {
            let mut list = NoSessions.catalog();
            let row = crate::catalog::entry_from(&descriptor(), BOX_ID, "Laptop", None);
            list.sessions = vec![row; 2];
            list
        }
    }
    let hub = TestHub::start(|_| HubServices::catalog_only(Arc::new(Duplicate)));
    let (reply, _) = measured(
        &hub,
        &hello::encode_list_changes(hub.token(), None).unwrap(),
    );
    assert!(reply.get("changes").is_none());
    assert_eq!(reply["sessions"].as_array().unwrap().len(), 2);
}
