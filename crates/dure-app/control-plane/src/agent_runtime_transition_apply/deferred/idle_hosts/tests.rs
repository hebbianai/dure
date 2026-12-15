//! The idle scan's reader over a real pass, a real store and a scripted
//! `hmux` ([`FakeHosts`]).

use dure_app::DomainStore;

use super::*;
use crate::host_pass::HostPass;
use crate::host_pass::tests::{FakeHosts, OTHER, RECOVERING, resting};

async fn pass(hosts: &FakeHosts, reader: &mut UnreadHostReader) {
    HostPass::default()
        .read(&hosts.state, &mut [reader as &mut dyn HostReader])
        .await
        .unwrap();
}

/// What Hmux answers for the session of FakeHosts' Agent `name` with
/// `liveness`, as `hmux session probe-batch` reports a session it found no
/// live Host for (`dead`) or could not probe in time (`unknown`).
fn verdict(name: &str, liveness: &str) -> serde_json::Value {
    serde_json::json!({
        "sessionId": format!("{name}-session"),
        "workspaceId": format!("{name}-workspace"),
        "liveness": liveness,
        "status": if liveness == "dead" { "not_found" } else { "unprobed" },
    })
}

async fn authority(hosts: &FakeHosts, agent_id: &AgentIdV1) -> AgentCheckpointBindingAuthorityV1 {
    hosts
        .state
        .store
        .agent_checkpoint_binding_authority(agent_id)
        .await
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn a_complete_pass_tells_which_hosts_hmux_found_dead() {
    let mut hosts = FakeHosts::new().await;
    // Every open native Agent, not only recovery's candidates.
    let answering = hosts.add("a", RECOVERING).await;
    let silent = hosts.add("b", OTHER).await;
    hosts.show("a", resting(1));
    hosts.answer("b", verdict("b", "dead"));
    let unread = Arc::new(UnreadHosts::default());
    let mut reader = unread.reader();
    unread.read_while(true);
    pass(&hosts, &mut reader).await;
    assert_eq!(hosts.probes(), vec![vec!["a".to_owned(), "b".to_owned()]]);
    assert!(unread.unread(&silent, &authority(&hosts, &silent).await));
    assert!(!unread.unread(&answering, &authority(&hosts, &answering).await));

    // Only the exact generation the pass probed is unread.
    let mut other = authority(&hosts, &silent).await;
    other.terminal_epoch = "b-other-terminal".into();
    assert!(!unread.unread(&silent, &other));

    // Once it answers, it is not.
    hosts.show("b", resting(1));
    pass(&hosts, &mut reader).await;
    assert!(!unread.unread(&silent, &authority(&hosts, &silent).await));
}

#[tokio::test]
async fn without_an_idle_policy_the_reader_reads_nothing_and_vouches_for_nothing() {
    let mut hosts = FakeHosts::new().await;
    let silent = hosts.add("b", OTHER).await;
    hosts.answer("b", verdict("b", "dead"));
    let unread = Arc::new(UnreadHosts::default());
    let mut reader = unread.reader();
    assert!(!reader.widens(&hosts.state));
    pass(&hosts, &mut reader).await;
    assert_eq!(hosts.probes(), Vec::<Vec<String>>::new());
    assert!(!unread.unread(&silent, &authority(&hosts, &silent).await));

    // A policy set and then cleared forgets what the pass found.
    unread.read_while(true);
    pass(&hosts, &mut reader).await;
    assert!(unread.unread(&silent, &authority(&hosts, &silent).await));
    unread.read_while(false);
    assert!(!unread.unread(&silent, &authority(&hosts, &silent).await));
}

#[tokio::test]
async fn a_host_hmux_could_not_tell_about_is_not_found_dead() {
    let mut hosts = FakeHosts::new().await;
    let silent = hosts.add("b", OTHER).await;
    let unread = Arc::new(UnreadHosts::default());
    let mut reader = unread.reader();
    unread.read_while(true);
    // Hmux could not probe it in time.
    hosts.answer("b", verdict("b", "unknown"));
    pass(&hosts, &mut reader).await;
    assert!(!unread.unread(&silent, &authority(&hosts, &silent).await));
    // The whole batch failed: the pass reads nothing, and proves nothing.
    hosts.print(None);
    pass(&hosts, &mut reader).await;
    assert!(!unread.unread(&silent, &authority(&hosts, &silent).await));
    // A pass that fails on a receipt it cannot read proves nothing either.
    hosts.print(Some("{}"));
    assert!(
        HostPass::default()
            .read(&hosts.state, &mut [&mut reader as &mut dyn HostReader])
            .await
            .is_err()
    );
    assert!(!unread.unread(&silent, &authority(&hosts, &silent).await));
}

#[tokio::test]
async fn a_complete_pass_vouches_for_three_of_its_intervals() {
    let mut hosts = FakeHosts::new().await;
    let silent = hosts.add("b", OTHER).await;
    hosts.answer("b", verdict("b", "dead"));
    let authority = authority(&hosts, &silent).await;
    let unread = Arc::new(UnreadHosts::default());
    let mut reader = unread.reader();
    unread.read_while(true);
    pass(&hosts, &mut reader).await;
    tokio::time::pause();
    tokio::time::advance(VOUCHES_FOR - Duration::from_secs(1)).await;
    assert!(unread.unread(&silent, &authority));
    tokio::time::advance(Duration::from_secs(1)).await;
    assert!(!unread.unread(&silent, &authority));
}
