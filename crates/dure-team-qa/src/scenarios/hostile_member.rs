//! A hostile member: a device the host took in, trying everything it may not
//! (contract 3.4, 9.1, 11 and 12, and the amendment's H2 and H3).
//!
//! What a removed member's app drops is the app's rule (contract 11) and is
//! checked with the app under test.

use super::kinds::existing_kinds;
use super::{Watcher, answered, ask_hello, query_kind};
use crate::Member;
use crate::credential::{Impersonating, Stranger};
use crate::device::{Device, Ending};
use crate::frames;
use crate::report::Report;
use crate::under_test::HostUnderTest;
use dure_hub_protocol::hello::HubRequest;

pub const SCENARIO: &str = "a hostile member";

pub const TEAM_KINDS_SERVED: &str = "a member's team query is answered";
pub const EXISTING_KINDS_CUT: &str = "a member's credential on any kind but the team's gets nothing, and no close_notify that a phone would delete its pairing on";
pub const STRANGERS_SILENCED: &str =
    "a token that proves no member gets the host's silence, ended with close_notify";
pub const OLD_TLS_SILENCED: &str = "a member's hello over TLS 1.2 gets the host's silence";
pub const REPLAY_SILENCED: &str =
    "a member's hello replayed on another session gets the host's silence";
pub const IMPERSONATION_SILENCED: &str =
    "a member's signature under another member's device id gets the host's silence";
pub const OTHER_ORGANIZATION_SILENCED: &str =
    "a member's hello for another organization gets the host's silence";
pub const PHONE_ID_SAYS_NOTHING: &str = "a member's credential on the phone hub's id gets nothing";
pub const REMOVAL_ENDS_WATCH: &str =
    "a removal ends the member's watch with revoked and the removal as its proof";
pub const REMOVED_HELLO_REVOKED: &str = "a removed member's next hello is answered revoked";

#[must_use]
pub fn run(host: &dyn HostUnderTest) -> Report {
    let mut report = Report::new(SCENARIO);
    let member = host.admit();
    let other = host.admit();
    let wait = host.clocks().frame;
    let team = Device::new(host.team_address());
    let organization_id = host.organization_id();

    report.check(TEAM_KINDS_SERVED, answered(&ask_hello(host, &member)));

    report.check(
        EXISTING_KINDS_CUT,
        // Nobody is judged here. A relay can bring a phone's dial to the team id,
        // whose certificate the phone pins too, and a phone takes a close in
        // order as this computer's word that it was removed.
        existing_kinds().iter().try_for_each(|request| {
            let transcript = team.call(
                member.credential.as_ref(),
                organization_id,
                request,
                &[],
                wait,
            );
            if transcript.is_cut() {
                Ok(())
            } else {
                Err(format!("{request:?}: {}", transcript.summary()))
            }
        }),
    );

    report.check(
        STRANGERS_SILENCED,
        Stranger::ALL.iter().try_for_each(|stranger| {
            let transcript = team.call_with(
                |_| stranger.token(),
                organization_id,
                &query_kind(host),
                &[frames::hello_query()],
                wait,
            );
            silent(&transcript).map_err(|seen| format!("{stranger:?}: {seen}"))
        }),
    );

    let old_tls = Device::speaking(host.team_address(), &[&rustls::version::TLS12]);
    report.check(
        OLD_TLS_SILENCED,
        silent(&old_tls.call(
            member.credential.as_ref(),
            organization_id,
            &query_kind(host),
            &[frames::hello_query()],
            wait,
        )),
    );

    report.check(REPLAY_SILENCED, replayed(host, &member));

    let impersonating = Impersonating {
        signer: member.credential.as_ref(),
        claims: other.device_id(),
    };
    report.check(
        IMPERSONATION_SILENCED,
        silent(&team.call(
            &impersonating,
            organization_id,
            &query_kind(host),
            &[frames::hello_query()],
            wait,
        )),
    );

    let elsewhere = HubRequest::TeamQueryV1 {
        organization_id: format!("{organization_id}-elsewhere"),
    };
    report.check(
        OTHER_ORGANIZATION_SILENCED,
        silent(&team.call_with(
            |facts| member.credential.token(facts),
            &format!("{organization_id}-elsewhere"),
            &elsewhere,
            &[frames::hello_query()],
            wait,
        )),
    );

    let phone = Device::new(host.phone_address()).call(
        member.credential.as_ref(),
        organization_id,
        &query_kind(host),
        &[frames::hello_query()],
        wait,
    );
    report.check(
        PHONE_ID_SAYS_NOTHING,
        if phone.acked.is_none() && phone.frames.is_empty() {
            Ok(())
        } else {
            Err(phone.summary())
        },
    );

    report.check(REMOVAL_ENDS_WATCH, removal_ends_watch(host, &member));
    report.check(REMOVED_HELLO_REVOKED, {
        let transcript = ask_hello(host, &member);
        revoked(transcript.refusal(), transcript.frames.last()).map_err(|()| transcript.summary())
    });
    report
}

/// The host's silence (contract 3.4): no byte, and a `close_notify`.
fn silent(transcript: &crate::device::Transcript) -> Result<(), String> {
    if transcript.is_silence() {
        Ok(())
    } else {
        Err(transcript.summary())
    }
}

/// A hello captured on one session and sent on another.
fn replayed(host: &dyn HostUnderTest, member: &Member) -> Result<(), String> {
    let team = Device::new(host.team_address());
    let wait = host.clocks().frame;
    let captured = team
        .connect(wait)
        .map(|session| {
            member
                .credential
                .token(&session.facts(host.organization_id()))
        })
        .map_err(|ending| format!("the first dial: {ending:?}"))?;
    silent(&team.call_with(
        |_| captured,
        host.organization_id(),
        &query_kind(host),
        &[frames::hello_query()],
        wait,
    ))
}

fn removal_ends_watch(host: &dyn HostUnderTest, member: &Member) -> Result<(), String> {
    let mut watcher = Watcher::open(host, member)?;
    host.remove(member);
    let clocks = host.clocks();
    let (frames, ending) = watcher.until_end(clocks.frame);
    let last = frames.last();
    revoked(last.and_then(frames::Frame::refusal), last)
        .map_err(|()| format!("frames {frames:?}, ended {ending:?}"))?;
    match ending {
        Some(Ending::After(crate::line::End::Closed)) => Ok(()),
        other => Err(format!("revoked came, then the watch ended {other:?}")),
    }
}

/// `code` is `revoked`, and `frame` carries a proof.
fn revoked(code: Option<&str>, frame: Option<&frames::Frame>) -> Result<(), ()> {
    let proof = frame
        .and_then(frames::Frame::refusal_why)
        .and_then(|why| why.get("proof"));
    if code == Some("revoked") && proof.is_some_and(|proof| !proof.is_null()) {
        Ok(())
    } else {
        Err(())
    }
}
