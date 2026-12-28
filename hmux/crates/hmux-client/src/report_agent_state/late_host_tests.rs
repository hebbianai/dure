//! A managed report whose Host answers late, never, or with a refusal
//! (#3588).
use super::late_host::{Answer, Fixture};
use super::*;
use crate::error::HostErrorCode;
use hmux_runtime_contract::ManagedAttachBrokerResponse;
use hmux_session_protocol::ErrorCode;
use std::io::ErrorKind;
use std::os::unix::net::UnixListener;

/// Long enough for a second try on any machine.
const AMPLE: Duration = Duration::from_secs(60);

/// A plain report, which a Host cannot tell from its repeat.
fn waiting_report() -> AgentStateReport {
    AgentStateReport {
        identity_only: false,
        conversation_identity: None,
        ..AgentStateReport::identity_only(ProviderConversationIdentity {
            provider_id: "codex".into(),
            conversation_id: "conversation-1".into(),
            previous_conversation_id: None,
            expected_fence: None,
        })
    }
}

impl Fixture {
    fn reporter(&self, wait: ReportWait) -> ManagedAgentStateReporter {
        ManagedAgentStateReporter::new(self.runtime(), self.path(), wait)
            .with_discovery_root(self.path().join("discovery"))
    }

    fn report(&self, bound: Duration) -> Result<AgentStateReportOutcome, ClientError> {
        self.reporter(ReportWait::Patient).report_agent_state_until(
            attach_request(),
            waiting_report(),
            None,
            Instant::now() + bound,
        )
    }
}

fn attach_request() -> ManagedAttachRequest {
    ManagedAttachRequest::new("session-1", "workspace-1").unwrap()
}

#[test]
fn a_hello_answered_late_is_tried_again_with_a_grant_of_its_own() {
    let fixture = Fixture::new();
    let host = fixture.host(vec![Answer::LeavesHello, Answer::AppliesReport]);

    let outcome = fixture.report(AMPLE).unwrap();

    assert_eq!(outcome, AgentStateReportOutcome::Applied);
    let received = host.join().unwrap();
    assert_eq!(received[0].proof.as_deref(), Some("grant-1"));
    assert_eq!(received[1].proof.as_deref(), Some("grant-2"));
    assert_eq!((received[0].reports, received[1].reports), (0, 1));
}

#[test]
fn a_host_that_never_answers_ends_the_report_at_its_bound() {
    let fixture = Fixture::new();
    // Listens, so the hello is delivered, and accepts nobody.
    let _host = UnixListener::bind(fixture.path().join("host.sock")).unwrap();
    // More than one hello deadline, less than two.
    let bound = Duration::from_secs(4);
    let started = Instant::now();

    let error = fixture.report(bound).unwrap_err();

    assert!(error.missed_deadline(), "{error:?}");
    assert!(started.elapsed() >= bound, "gave up before its bound");
    assert!(fixture.broker_runs() >= 2, "one try only");
}

#[test]
fn a_refusal_is_not_repeated() {
    for (code, refused) in [
        (
            ErrorCode::AuthorizationDenied,
            HostErrorCode::AuthorizationDenied,
        ),
        // At its connection cap a Host answers, and says no.
        (ErrorCode::ResourceLimit, HostErrorCode::ResourceLimit),
    ] {
        let fixture = Fixture::new();
        let host = fixture.host(vec![Answer::RefusesHello(code)]);

        let error = fixture.report(AMPLE).unwrap_err();

        assert!(
            matches!(&error, ClientError::HostRefused { code, .. } if *code == refused),
            "{error:?}"
        );
        assert_eq!(fixture.broker_runs(), 1);
        assert_eq!(host.join().unwrap()[0].reports, 0);
    }
}

#[test]
fn a_host_that_is_gone_fails_the_first_try() {
    let fixture = Fixture::new();
    let error = fixture.report(AMPLE).unwrap_err();
    assert_eq!(error.code(), "hmux_endpoint_unavailable");
    assert_eq!(fixture.broker_runs(), 1);

    let fixture = Fixture::new();
    let host = fixture.host(vec![Answer::Closes]);
    fixture.report(AMPLE).unwrap_err();
    assert_eq!(fixture.broker_runs(), 1);
    host.join().unwrap();
}

#[test]
fn a_late_receipt_is_waited_for_and_the_report_sent_once() {
    let fixture = Fixture::new();
    let host = fixture.host(vec![Answer::AppliesReportLate(
        REPORT_RECEIPT_TIMEOUT + Duration::from_millis(200),
    )]);

    let outcome = fixture.report(AMPLE);

    assert_eq!(host.join().unwrap()[0].reports, 1);
    assert_eq!(outcome.unwrap(), AgentStateReportOutcome::Applied);
    assert_eq!(fixture.broker_runs(), 1);
}

#[test]
fn a_report_without_a_receipt_is_not_sent_again() {
    let fixture = Fixture::new();
    let host = fixture.host(vec![Answer::TakesReport]);

    let error = fixture.report(Duration::from_secs(4)).unwrap_err();

    assert!(error.missed_deadline(), "{error:?}");
    assert_eq!(fixture.broker_runs(), 1);
    assert_eq!(host.join().unwrap()[0].reports, 1);
}

/// The broker asks the Host for the grant over a hello of its own, before the
/// report has one.
#[test]
fn a_grant_the_host_did_not_answer_in_time_is_asked_for_again() {
    let late = ClientError::Io {
        operation: "hello_ack",
        source: std::io::Error::new(ErrorKind::TimedOut, "no Hmux frame arrived"),
    };
    let gone = ClientError::EndpointUnavailable {
        source: std::io::Error::from(ErrorKind::ConnectionRefused),
    };
    let refused = |error: &ClientError| {
        ManagedAttachBrokerResponse::refused(
            crate::managed_attach_refusal_code(error),
            error.to_string(),
        )
    };

    let fixture = Fixture::new();
    fixture.broker_answers(1, &refused(&late));
    let host = fixture.host(vec![Answer::AppliesReport]);
    assert_eq!(
        fixture.report(AMPLE).unwrap(),
        AgentStateReportOutcome::Applied
    );
    assert_eq!(fixture.broker_runs(), 2);
    assert_eq!(host.join().unwrap()[0].reports, 1);

    let fixture = Fixture::new();
    fixture.broker_answers(1, &refused(&gone));
    let error = fixture.report(AMPLE).unwrap_err();
    assert_eq!(error.code(), "hmux_managed_attach_refused");
    assert_eq!(fixture.broker_runs(), 1);
}

/// Codex's driver holds a person's input back while it waits, so a silent
/// Host costs it one try. A late one is for its own recovery to tell again.
#[test]
fn one_try_ends_at_the_first_step_the_host_does_not_answer() {
    let fixture = Fixture::new();
    let host = fixture.host(vec![Answer::LeavesHello, Answer::AppliesReport]);

    let error = fixture
        .reporter(ReportWait::OneTry)
        .report_agent_state_for_fence(attach_request(), waiting_report(), fixture.fence())
        .unwrap_err();

    assert!(error.missed_deadline(), "{error:?}");
    assert_eq!(fixture.broker_runs(), 1);

    // The Host is still there for the next report.
    let outcome = fixture
        .reporter(ReportWait::OneTry)
        .report_agent_state(attach_request(), waiting_report())
        .unwrap();
    assert_eq!(outcome, AgentStateReportOutcome::Applied);
    let received = host.join().unwrap();
    assert_eq!((received[0].reports, received[1].reports), (0, 1));
}

/// The Host's start and its answers share one wait, so a launch waits for
/// them once and not once for each.
#[test]
fn a_patient_report_waits_once_for_the_start_and_the_answer() {
    let asked = Instant::now();
    let after = |seconds| asked + Duration::from_secs(seconds);

    assert_eq!(patient_deadline(asked, asked), after(20));
    assert_eq!(patient_deadline(asked, after(12)), after(20));
    // A Host that took it all to start still gets one step's time.
    assert_eq!(patient_deadline(asked, after(20)), after(23));
}

/// Bounded grant and state-report helpers honor short caller deadlines against
/// a silent Host instead of waiting out the default multi-second timeouts (#4912).
#[test]
fn grant_and_report_before_respect_short_caller_deadlines_on_silent_host() {
    let temp = tempfile::tempdir().unwrap();
    let socket = temp.path().join("silent-host.sock");
    let _listener = UnixListener::bind(&socket).unwrap();
    let manifest = super::late_host::managed_manifest(
        &socket,
        &[
            "screen_snapshot",
            "live_output",
            AGENT_STATE_REPORT_CAPABILITY,
            MANAGED_AUTHORIZATION_GRANT_CAPABILITY,
        ],
    );
    let session = LocalSession::from_manifest(manifest).unwrap();

    let grant_start = Instant::now();
    let grant_err = session
        .request_managed_authorization_grant_before(grant_start + Duration::from_millis(300))
        .unwrap_err();
    assert!(grant_err.missed_deadline(), "{grant_err:?}");
    assert!(
        grant_start.elapsed() < Duration::from_secs(2),
        "grant exceeded short deadline: {:?}",
        grant_start.elapsed()
    );

    let report_start = Instant::now();
    let report_err = session
        .report_agent_state_before(
            waiting_report(),
            Some("grant-1".into()),
            report_start + Duration::from_millis(300),
        )
        .unwrap_err();
    assert!(report_err.missed_deadline(), "{report_err:?}");
    assert!(
        report_start.elapsed() < Duration::from_secs(2),
        "report exceeded short deadline: {:?}",
        report_start.elapsed()
    );
}
