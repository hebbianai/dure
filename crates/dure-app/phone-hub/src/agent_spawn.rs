//! New is a closed bridge to the backend's Run operation. Older launch frames
//! remain served independently for older phones.
use crate::permission::{self, Asks, PhonePermission};
use crate::roundtrip::ROUND_TRIP_DEADLINE;
use dure_hub_protocol::agent_spawn::{Answer, Ask, Failure};
use dure_hub_protocol::frame::FrameError;
use serde_json::Value;
use std::path::Path;
use std::time::Duration;

pub trait AgentSpawnBackend: Send + Sync {
    fn offered(&self) -> bool;
    fn queue_offered(&self) -> bool {
        false
    }
    fn request(
        &self,
        ask: Ask,
        body: Value,
        catalog: Option<dure_hub_protocol::HubCatalog>,
        within: Duration,
        permission: Asks<'_>,
    ) -> Result<Value, Failure>;
}

pub fn answer(
    backend: Option<&dyn AgentSpawnBackend>,
    ask: Ask,
    body: Result<Value, FrameError>,
    home: Option<&Path>,
    permission: &PhonePermission,
    catalog: Option<dure_hub_protocol::HubCatalog>,
) -> Answer {
    let result = (|| {
        // Recheck after reading the frame, not only when the hello was admitted.
        if ask.is_write() && permission.to_write().is_err() {
            return Err(Failure::terminal("phone_not_paired", permission::ENDED));
        }
        let backend = backend
            .filter(|backend| backend.offered() && (!ask.is_queue() || backend.queue_offered()))
            .ok_or_else(|| {
                Failure::terminal(
                    "backend_expectation_mismatch",
                    if ask.is_queue() {
                        "Update the backend to view or manage waiting starts."
                    } else {
                        "Update the backend to start a new agent from this note."
                    },
                )
            })?;
        let mut body = body.map_err(|_| {
            Failure::terminal("agent_spawn_request_invalid", "Invalid agent start request")
        })?;
        if ask == Ask::Start
            && let Some(path) = body.pointer("/place/path").and_then(Value::as_str)
        {
            let path = crate::folder_browser::resolve(home, path).map_err(|message| {
                Failure::terminal("backend_project_root_unavailable", &message)
            })?;
            body["place"]["path"] = Value::String(path);
        }
        backend.request(
            ask,
            body,
            catalog,
            ROUND_TRIP_DEADLINE,
            if ask.is_write() {
                Asks::Writes(permission)
            } else {
                Asks::Reads
            },
        )
    })();
    match result {
        Ok(result) => Answer::result(result),
        Err(error) => Answer::failed(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_hub::TestHub;
    use dure_hub_protocol::agent_spawn::{self as wire, Outcome};
    use dure_hub_protocol::hello::HubRequest;
    use serde_json::json;
    use std::io::Write;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };

    struct Backend {
        offered: AtomicBool,
        queue_offered: AtomicBool,
        starts: AtomicUsize,
    }
    impl AgentSpawnBackend for Backend {
        fn offered(&self) -> bool {
            self.offered.load(Ordering::SeqCst)
        }
        fn queue_offered(&self) -> bool {
            self.queue_offered.load(Ordering::SeqCst)
        }
        fn request(
            &self,
            ask: Ask,
            _: Value,
            _: Option<dure_hub_protocol::HubCatalog>,
            _: Duration,
            asks: Asks<'_>,
        ) -> Result<Value, Failure> {
            if ask.is_write() {
                assert!(asks.may_go_on());
                self.starts.fetch_add(1, Ordering::SeqCst);
            }
            Ok(json!({"schemaVersion":1}))
        }
    }

    #[test]
    fn catalog_omits_new_when_its_backend_does_not_offer_the_capability() {
        let backend = Arc::new(Backend {
            offered: AtomicBool::new(false),
            queue_offered: AtomicBool::new(false),
            starts: AtomicUsize::new(0),
        });
        let hub = TestHub::start(|services| services.serving_agent_spawn(backend.clone()));
        let before = dure_hub_protocol::catalog::read(&mut hub.ask(HubRequest::Catalog)).unwrap();
        assert!(before.agent_spawn.is_none());
        backend.offered.store(true, Ordering::SeqCst);
        let after = dure_hub_protocol::catalog::read(&mut hub.ask(HubRequest::Catalog)).unwrap();
        assert_eq!(
            after.agent_spawn.unwrap().capabilities,
            vec![wire::CAPABILITY]
        );
        backend.queue_offered.store(true, Ordering::SeqCst);
        let with_queue =
            dure_hub_protocol::catalog::read(&mut hub.ask(HubRequest::Catalog)).unwrap();
        assert_eq!(
            with_queue.agent_spawn.unwrap().capabilities,
            vec![wire::CAPABILITY, wire::QUEUE_CAPABILITY]
        );
    }

    #[test]
    fn queue_requests_refuse_when_backend_omits_queue_capability_and_recheck_permission() {
        let backend = Arc::new(Backend {
            offered: AtomicBool::new(true),
            queue_offered: AtomicBool::new(false),
            starts: AtomicUsize::new(0),
        });
        let hub = TestHub::start(|services| services.serving_agent_spawn(backend.clone()));
        let mut phone = hub.ask(HubRequest::AgentSpawnQueueListV1);
        phone
            .write_all(&wire::encode_request(&json!({"schemaVersion":1}), Ask::QueueList).unwrap())
            .unwrap();
        phone.flush().unwrap();
        let refused = wire::read_answer(&mut phone).unwrap();
        assert!(
            matches!(&refused.outcome, Outcome::Error(Failure { code, .. }) if code == "backend_expectation_mismatch"),
            "{refused:?}"
        );

        backend.queue_offered.store(true, Ordering::SeqCst);
        let mut write_phone = hub.ask(HubRequest::AgentSpawnQueueStartNowV1);
        hub.remove_phone();
        hub.connections().let_go_of_all();
        write_phone
            .write_all(
                &wire::encode_request(
                    &json!({"schemaVersion":1,"queueId":"queue-1"}),
                    Ask::QueueStartNow,
                )
                .unwrap(),
            )
            .unwrap();
        write_phone.flush().unwrap();
        let answer = wire::read_answer(&mut write_phone).unwrap();
        assert!(
            matches!(&answer.outcome, Outcome::Error(Failure { code, .. }) if code == "phone_not_paired"),
            "{answer:?}"
        );
        assert_eq!(backend.starts.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn start_rechecks_permission_after_its_acknowledgement_and_before_its_body() {
        let backend = Arc::new(Backend {
            offered: AtomicBool::new(true),
            queue_offered: AtomicBool::new(false),
            starts: AtomicUsize::new(0),
        });
        let hub = TestHub::start(|services| services.serving_agent_spawn(backend.clone()));
        let mut phone = hub.ask(HubRequest::AgentSpawnStartV1);
        hub.remove_phone();
        // End the live permission as removal does, but keep the socket so the
        // test observes the refusal after the body instead of a disconnect.
        hub.connections().let_go_of_all();
        let body = json!({"schemaVersion":1,"idempotencyKey":"same","note":"Keep it","place":{"kind":"no_project"}});
        phone
            .write_all(&wire::encode_request(&body, Ask::Start).unwrap())
            .unwrap();
        phone.flush().unwrap();
        let answer = wire::read_answer(&mut phone).unwrap();
        assert!(
            matches!(&answer.outcome, Outcome::Error(Failure { code, .. }) if code == "phone_not_paired"),
            "{answer:?}"
        );
        assert_eq!(backend.starts.load(Ordering::SeqCst), 0);
    }
}
