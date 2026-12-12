//! A host older than the app (Design v2 8.3, contract 9.1 and 10).
//!
//! A build that predates team organizations never registers a team id, so an
//! app reaches nothing there: the relay says the computer is unknown or
//! offline, which an app must never read as a refusal or as the host's
//! silence. A team host that lacks a feature says so by name. A host newer
//! than the app is the app's to read (unknown features and frames passed
//! over), and is checked with the app under test.

use super::{ask_hello, query_kind, retrying};
use crate::device::{Device, Ending};
use crate::frames::{self, Frame};
use crate::report::Report;
use crate::under_test::HostUnderTest;
use dure_hub_client::HubAddress;
use dure_hub_protocol::hello::HubRequest;
use dure_hub_protocol::relay::RelayUnavailable;
use serde_json::json;

pub const SCENARIO: &str = "a host older than the app";

pub const NEVER_REGISTERED_UNKNOWN: &str =
    "a team id no host registered is unknown at the relay, and no host's word";
pub const CONTRACT_FEATURES_LISTED: &str =
    "the host's hello lists signatures.v1, members.v1 and join.v1";
pub const MISSING_FEATURE_NAMED: &str =
    "a request that requires a feature the host lacks is refused feature_missing, naming it";
pub const DOWNGRADED_HOST_OFFLINE: &str =
    "a host downgraded to a build without team kinds is offline on its team id, and no host's word";

/// A feature no host speaks.
pub const LATER_FEATURE: &str = "qa.later.v1";

/// The features an app shows nothing without (contract 10).
pub const CONTRACT_FEATURES: [&str; 3] = ["signatures.v1", "members.v1", "join.v1"];

/// Ends with downgrading the host, so it runs last on a host of its own.
#[must_use]
pub fn run(host: &dyn HostUnderTest) -> Report {
    let mut report = Report::new(SCENARIO);
    let member = host.admit();
    let wait = host.clocks().frame;
    let organization_id = host.organization_id();

    let nowhere = HubAddress {
        server_id: format!("{}-never", host.team_address().server_id),
        ..host.team_address().clone()
    };
    report.check(
        NEVER_REGISTERED_UNKNOWN,
        relay_says(&nowhere, host, &member, RelayUnavailable::Unknown),
    );

    report.check(CONTRACT_FEATURES_LISTED, {
        let transcript = ask_hello(host, &member);
        let features = transcript
            .frames
            .last()
            .and_then(|frame| frame.value.pointer("/document/with/features"))
            .and_then(|features| features.as_array().cloned())
            .unwrap_or_default();
        match CONTRACT_FEATURES
            .iter()
            .find(|feature| !features.contains(&json!(feature)))
        {
            None => Ok(()),
            Some(feature) => Err(format!("{feature} is missing: {}", transcript.summary())),
        }
    });

    let team = Device::new(host.team_address());
    let asks = [
        (
            query_kind(host),
            frames::query(
                &[LATER_FEATURE],
                json!({ "read": "conversations", "limit": 1 }),
            ),
        ),
        (
            HubRequest::TeamWatchV1 {
                organization_id: organization_id.to_string(),
            },
            Frame::of(json!({ "frame": "watch", "requires": ["watch.v1", LATER_FEATURE] })),
        ),
    ];
    report.check(
        MISSING_FEATURE_NAMED,
        asks.iter().try_for_each(|(request, frame)| {
            let transcript = team.call(
                member.credential.as_ref(),
                organization_id,
                request,
                std::slice::from_ref(frame),
                wait,
            );
            let named = transcript
                .frames
                .last()
                .and_then(Frame::refusal_why)
                .and_then(|why| why.get("feature"));
            if transcript.refusal() == Some("feature_missing")
                && named == Some(&json!(LATER_FEATURE))
            {
                Ok(())
            } else {
                Err(format!("{request:?}: {}", transcript.summary()))
            }
        }),
    );

    host.downgrade();
    // The relay learns that the host left when it notices the control
    // connection end. A dial before that waits for a host that is gone.
    report.check(
        DOWNGRADED_HOST_OFFLINE,
        retrying(wait * 3, || {
            relay_says(
                host.team_address(),
                host,
                &member,
                RelayUnavailable::Offline,
            )
        }),
    );
    report
}

/// A member's hello to `address` is answered by the relay with `reason`, and
/// by nobody else.
fn relay_says(
    address: &HubAddress,
    host: &dyn HostUnderTest,
    member: &crate::Member,
    reason: RelayUnavailable,
) -> Result<(), String> {
    let transcript = Device::new(address).call(
        member.credential.as_ref(),
        host.organization_id(),
        &query_kind(host),
        &[frames::hello_query()],
        host.clocks().frame,
    );
    if transcript.ending == Ending::Relay(reason) {
        Ok(())
    } else {
        Err(transcript.summary())
    }
}
