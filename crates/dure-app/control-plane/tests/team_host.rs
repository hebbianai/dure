//! The team space's scenarios (#1435) against the real backend: this crate's
//! own program hosts an organization behind a relay of the test's own, and its
//! members joined with real keys.
//!
//! The scenarios and the rules they check are `dure-team-qa`'s. There they run
//! against a host written from the contract's text, with each rule broken once
//! to show that the scenario sees it.

#[path = "../../provider-runtime/src/fixture_files.rs"]
pub mod fixture_files;

#[allow(dead_code)]
#[path = "../src/fixture_executable.rs"]
mod fixture_executable;

#[path = "team_host/backend.rs"]
mod backend;
#[path = "team_host/harbor.rs"]
mod harbor;
#[path = "team_host/keys.rs"]
mod keys;

use std::net::TcpListener;
use std::sync::Arc;
use std::time::Duration;

use dure_relay::{DialRate, Relay, RelayLimits};
use dure_team_qa::scenarios::{flood, hostile_member, idle_watch, versions};
use dure_team_qa::{Clocks, Report};
use harbor::Harbor;

/// Harbor behind a relay of its own on a loopback port, which cuts a
/// connection that says nothing for as long as `clocks` says.
///
/// Every device here dials from one address, where the deployed relay would see
/// strangers and members come from places of their own. So this relay lets every
/// dial through, and what a scenario sees is the host's doing.
fn harbor(clocks: Clocks) -> Harbor {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let endpoint = listener.local_addr().unwrap().to_string();
    let relay = Arc::new(Relay::with_limits(RelayLimits {
        pipe_idle: clocks.relay_idle,
        dial_rate: DialRate {
            burst: 1,
            every: Duration::ZERO,
        },
        ..RelayLimits::default()
    }));
    std::thread::spawn(move || dure_relay::serve(&listener, &relay));
    Harbor::found(&endpoint, clocks)
}

fn held(report: &Report) {
    println!("{report}");
    assert!(report.held(), "{report}");
}

#[test]
#[cfg_attr(
    windows,
    ignore = "the phone hub can't be turned on on Windows yet (#1954)"
)]
fn a_hostile_member_gets_nothing_it_may_not_have() {
    held(&hostile_member::run(&harbor(Clocks::CONTRACT)));
}

#[test]
#[cfg_attr(
    windows,
    ignore = "the phone hub can't be turned on on Windows yet (#1954)"
)]
fn strangers_who_flood_the_team_id_keep_no_member_out() {
    let flood = flood::Flood::default();
    held(&flood::run(&harbor(Clocks::CONTRACT), flood));
}

#[test]
#[cfg_attr(
    windows,
    ignore = "the phone hub can't be turned on on Windows yet (#1954)"
)]
fn an_app_newer_than_the_host_is_told_what_the_host_lacks() {
    held(&versions::run(&harbor(Clocks::CONTRACT)));
}

/// The host writes on a quiet watch often enough to outlive the relay's cut.
/// The deployed relay cuts after 15 minutes; this one after 20 seconds, which is
/// still longer than the host may be quiet.
#[test]
#[cfg_attr(
    windows,
    ignore = "the phone hub can't be turned on on Windows yet (#1954)"
)]
fn a_quiet_watch_outlives_a_relay_that_cuts_idle_connections() {
    let clocks = Clocks {
        ping: Duration::from_secs(5),
        relay_idle: Duration::from_secs(20),
        ..Clocks::CONTRACT
    };
    held(&idle_watch::run_pinging(&harbor(clocks)));
}

/// The same on the relay's real cut.
#[test]
#[ignore = "takes 19 minutes"]
fn a_quiet_watch_outlives_the_deployed_relays_cut() {
    held(&idle_watch::run_pinging(&harbor(Clocks::CONTRACT)));
}

#[test]
#[ignore = "takes 5 minutes"]
fn a_watch_whose_client_never_pings_is_ended() {
    held(&idle_watch::run_never_pinging(&harbor(Clocks::CONTRACT)));
}
