//! A phone asked to change one setting of the desktop's Agent, such as muting
//! its notifications.
//!
//! # Why the screen answers
//!
//! The setting is a field of the Agent record the desktop client owns and
//! saves (`agentNotificationMute.ts` owns the mute). This module delivers the
//! request there and waits, like [`super::session_account`]; a Rust copy of
//! the record would be a second owner.
//!
//! # What is decided here
//!
//! Only that the request names an agent. Whether this desktop has that agent
//! is the screen's to say.

use dure_hub_protocol::agent_setting::{AgentSetting, AgentSettingRefusal, HubAgentSettingResult};
use serde::Serialize;
use std::time::Duration;

/// What the screen is asked.
#[derive(Clone, Debug, Serialize)]
pub struct AgentSettingRequest {
    /// The catalog row's `presentation.agent_id`.
    pub agent_id: String,
    pub setting: AgentSetting,
}

/// The side that owns the Agent record — the desktop screen.
pub trait AgentSettingSink: Send + Sync {
    fn deliver(&self, request: AgentSettingRequest) -> HubAgentSettingResult;
}

/// Round trips still waiting for the screen. The rules are [`super::roundtrip`]'s.
pub type PendingAgentSetting = super::roundtrip::PendingRoundTrips<HubAgentSettingResult>;

impl super::roundtrip::RoundTrip for HubAgentSettingResult {
    const PREFIX: &'static str = "agent-setting";
    const EVENT: &'static str = "hub://agent-setting";
    /// Setting a field on the Agent record takes the screen a frame. Well
    /// inside the phone's read timeout (`hub_client::REQUEST_TIMEOUT`, 20 s),
    /// so a silent screen reaches the person as `screen_silent`, not as the
    /// phone giving up on the hub.
    const DEADLINE: Duration = Duration::from_secs(8);

    fn undeliverable() -> Self {
        Self::refused(
            "Could not forward the request to the desktop client",
            AgentSettingRefusal::ScreenUnreachable,
        )
    }

    /// The setting carries its value, so asking again is safe: the phone
    /// may offer the same press once more.
    fn timed_out() -> Self {
        Self::refused(
            "The desktop client did not respond in time",
            AgentSettingRefusal::ScreenSilent,
        )
    }
}

/// Change the setting, once the request names an agent.
pub fn answer(
    sink: Option<&dyn AgentSettingSink>,
    agent_id: String,
    setting: AgentSetting,
) -> HubAgentSettingResult {
    if agent_id.trim().is_empty() {
        return HubAgentSettingResult::refused(
            "The request names no agent",
            AgentSettingRefusal::InvalidRequest,
        );
    }
    match sink {
        Some(sink) => sink.deliver(AgentSettingRequest { agent_id, setting }),
        None => HubAgentSettingResult::refused(
            "This desktop cannot change agent settings",
            AgentSettingRefusal::ScreenUnreachable,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Recorder(Mutex<Vec<serde_json::Value>>);

    impl AgentSettingSink for Recorder {
        fn deliver(&self, request: AgentSettingRequest) -> HubAgentSettingResult {
            self.0
                .lock()
                .unwrap()
                .push(serde_json::to_value(&request).unwrap());
            HubAgentSettingResult::applied()
        }
    }

    const MUTE: AgentSetting = AgentSetting::NotificationsMuted { muted: true };

    /// The screen hears the agent and the setting under the names its
    /// dispatch type reads (`agentSettingWire.ts`).
    #[test]
    fn a_setting_reaches_the_screen_as_the_phone_sent_it() {
        let screen = Recorder::default();

        let result = answer(Some(&screen), "agent-1".to_string(), MUTE);

        assert!(result.applied);
        assert_eq!(
            screen.0.lock().unwrap().as_slice(),
            [serde_json::json!({
                "agent_id": "agent-1",
                "setting": { "kind": "notifications_muted", "muted": true },
            })]
        );
    }

    #[test]
    fn a_request_without_an_agent_stops_at_the_hub() {
        let screen = Recorder::default();

        let result = answer(Some(&screen), "  ".to_string(), MUTE);

        assert!(!result.applied);
        assert_eq!(result.code, Some(AgentSettingRefusal::InvalidRequest));
        assert!(screen.0.lock().unwrap().is_empty());
    }

    #[test]
    fn a_desktop_without_a_screen_says_so() {
        let result = answer(None, "agent-1".to_string(), MUTE);

        assert!(!result.applied);
        assert_eq!(result.code, Some(AgentSettingRefusal::ScreenUnreachable));
    }

    struct NoSessions;

    impl crate::hub::server::CatalogSource for NoSessions {
        fn catalog(&self) -> dure_hub_protocol::HubCatalog {
            dure_hub_protocol::HubCatalog {
                hub_catalog_version: dure_hub_protocol::HUB_CATALOG_VERSION,
                sessions: Vec::new(),
                unreachable: Vec::new(),
                layout: None,
                chat_sessions: Vec::new(),
                push_registration: None,
            }
        }
    }

    /// A paired phone's greeting reaches the screen's side and its answer
    /// comes back framed, the path `mobile/src-tauri` reads.
    #[test]
    fn a_paired_phone_hears_whether_its_setting_was_applied() {
        use std::io::Write as _;
        use std::sync::Arc;

        let _ = rustls::crypto::ring::default_provider().install_default();
        let root = tempfile::tempdir().unwrap();
        let certificate = crate::hub::identity::load_or_create_certificate(root.path()).unwrap();
        let registry = Arc::new(crate::hub::devices::DeviceRegistry::new(root.path()));
        let token = registry.register("test phone".into()).unwrap().token;
        let screen = Arc::new(Recorder::default());
        let server = crate::hub::server::HubServer::default();
        let port = server
            .start_with_gateway(
                "127.0.0.1",
                0,
                &certificate,
                registry,
                crate::hub::server::HubServices::catalog_only(Arc::new(NoSessions))
                    .changing_agent_settings(screen.clone()),
            )
            .unwrap()
            .port
            .unwrap();
        let mut roots = rustls::RootCertStore::empty();
        roots
            .add(rustls::pki_types::CertificateDer::from(certificate.der))
            .unwrap();
        let config = rustls::ClientConfig::builder()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let socket = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        socket
            .set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .unwrap();
        let mut tls = rustls::StreamOwned::new(
            rustls::ClientConnection::new(
                Arc::new(config),
                "hebbian-hub.local".try_into().unwrap(),
            )
            .unwrap(),
            socket,
        );

        let greeting = dure_hub_protocol::hello::encode_hello_for(
            &token,
            dure_hub_protocol::hello::HubRequest::SetAgentSettingV1 {
                agent_id: "agent-1".to_string(),
                setting: MUTE,
            },
        )
        .unwrap();
        tls.write_all(&greeting).unwrap();
        tls.flush().unwrap();
        dure_hub_protocol::hello::read_ack(&mut tls).unwrap();
        let result = dure_hub_protocol::agent_setting::read(&mut tls).unwrap();
        server.stop();

        assert!(result.applied);
        assert_eq!(screen.0.lock().unwrap().len(), 1);
    }
}
