//! Each scenario through a real relay, against the fake host: one that keeps
//! the contract passes every rule, and one that breaks a rule is caught by
//! the scenario that names it.

use dure_relay::{DialRate, Relay, RelayLimits};
use dure_team_qa::Clocks;
use dure_team_qa::fake::{FakeHost, Fault};
use dure_team_qa::scenarios::{flood, hostile_member, idle_watch, versions};
use std::net::TcpListener;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

/// A relay in this process, on a loopback port of its own, with the idle cut
/// of the fast clocks.
///
/// Every device here dials from this machine, where the deployed relay would
/// see strangers and members come from places of their own. So this relay lets
/// every dial through, and what a scenario sees is the host's doing.
fn relay() -> String {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("a loopback port");
    let endpoint = listener.local_addr().expect("bound").to_string();
    let relay = Arc::new(Relay::with_limits(RelayLimits {
        pipe_idle: Clocks::FAST.relay_idle,
        dial_rate: DialRate {
            burst: 1,
            every: Duration::ZERO,
        },
        ..RelayLimits::default()
    }));
    thread::spawn(move || dure_relay::serve(&listener, &relay));
    endpoint
}

fn host(fault: Fault) -> FakeHost {
    FakeHost::start(&relay(), Clocks::FAST, fault).expect("the relay takes the fake host")
}

#[test]
fn the_relay_cut_the_contract_clocks_name_is_the_relays() {
    assert_eq!(Clocks::CONTRACT.relay_idle, dure_relay::PIPE_IDLE_TIMEOUT);
}

#[test]
fn a_host_that_keeps_the_contract_passes_every_scenario() {
    let runs = [
        thread::spawn(|| hostile_member::run(&host(Fault::None))),
        thread::spawn(|| flood::run(&host(Fault::None), flood::Flood::default())),
        thread::spawn(|| idle_watch::run(&host(Fault::None))),
        thread::spawn(|| versions::run(&host(Fault::None))),
    ];
    for run in runs {
        let report = run.join().expect("the scenario ran");
        println!("{report}");
        assert!(report.held(), "{report}");
    }
}

/// Run `scenario` against a host with each fault, and expect the rule beside
/// it broken.
fn each_fault_is_seen(
    scenario: impl Fn(&FakeHost) -> dure_team_qa::Report + Send + Sync + Copy + 'static,
    faults: &[(Fault, &'static str)],
) {
    let runs: Vec<_> = faults
        .iter()
        .map(|&(fault, rule)| thread::spawn(move || (fault, rule, scenario(&host(fault)))))
        .collect();
    for run in runs {
        let (fault, rule, report) = run.join().expect("the scenario ran");
        println!("with {fault:?}: {report}");
        assert!(
            report.broke(rule),
            "{fault:?} should break \"{rule}\"\n{report}"
        );
    }
}

#[test]
fn the_hostile_member_scenario_sees_a_host_that_gives_a_member_too_much() {
    each_fault_is_seen(
        |host| hostile_member::run(host),
        &[
            (
                Fault::ServesExistingKinds,
                hostile_member::EXISTING_KINDS_CUT,
            ),
            (
                Fault::SilencesExistingKinds,
                hostile_member::EXISTING_KINDS_CUT,
            ),
            (
                Fault::CutsInsteadOfSilence,
                hostile_member::STRANGERS_SILENCED,
            ),
            (
                Fault::TakesReplayedCredential,
                hostile_member::REPLAY_SILENCED,
            ),
            (
                Fault::TakesReplayedCredential,
                hostile_member::IMPERSONATION_SILENCED,
            ),
            (Fault::KeepsRemovedWatch, hostile_member::REMOVAL_ENDS_WATCH),
        ],
    );
}

#[test]
fn the_flood_scenario_sees_a_pool_that_strangers_can_fill() {
    each_fault_is_seen(
        |host| flood::run(host, flood::Flood::default()),
        &[
            (Fault::RefusesWhenFull, flood::MEMBERS_REACH),
            (Fault::RefusesWhenFull, flood::OWNER_REACHES),
            (Fault::KeepsEndedInPool, flood::MEMBERS_RECOVER),
            (Fault::PoolCountsMembers, flood::WATCH_SURVIVES),
        ],
    );
}

#[test]
fn the_idle_watch_scenario_sees_a_host_that_lets_a_watch_go_silent() {
    each_fault_is_seen(
        |host| idle_watch::run(host),
        &[
            (Fault::NeverQuiet, idle_watch::OUTLIVES_RELAY_CUT),
            (Fault::NeverQuiet, idle_watch::QUIET_IN_TIME),
            (Fault::KeepsSilentWatch, idle_watch::SILENT_CLIENT_ENDED),
            (Fault::HurriesSilentWatch, idle_watch::SILENT_CLIENT_ENDED),
        ],
    );
}

#[test]
fn the_versions_scenario_sees_a_host_that_does_not_say_what_it_lacks() {
    each_fault_is_seen(
        |host| versions::run(host),
        &[
            (Fault::IgnoresRequires, versions::MISSING_FEATURE_NAMED),
            (Fault::OlderContract, versions::CONTRACT_FEATURES_LISTED),
        ],
    );
}

#[test]
fn a_removed_member_that_pipelines_frames_still_reads_revoked_reliably() {
    use dure_hub_protocol::hello::HubRequest;
    use dure_team_qa::HostUnderTest as _;
    use dure_team_qa::device::{Device, Ending};
    use dure_team_qa::frames;
    use dure_team_qa::line::End;

    let fake = host(Fault::None);
    let member = fake.admit();
    fake.remove(&member);
    let device = Device::new(fake.team_address());
    let request = HubRequest::TeamQueryV1 {
        organization_id: fake.organization_id().to_string(),
    };
    let pipelined = [
        frames::hello_query(),
        frames::hello_query(),
        frames::hello_query(),
    ];

    for attempt in 0..50 {
        let transcript = device.call(
            member.credential.as_ref(),
            fake.organization_id(),
            &request,
            &pipelined,
            fake.clocks().frame,
        );
        assert_eq!(
            transcript.refusal(),
            Some("revoked"),
            "attempt {attempt}: {}",
            transcript.summary()
        );
        assert_eq!(
            transcript.ending,
            Ending::After(End::Closed),
            "attempt {attempt}: {}",
            transcript.summary()
        );
    }
}
