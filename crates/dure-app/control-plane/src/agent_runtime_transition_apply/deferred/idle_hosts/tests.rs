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
async fn a_complete_pass_tells_which_hosts_did_not_answer_healthy() {
    let mut hosts = FakeHosts::new().await;
    // Every open native Agent, not only recovery's candidates.
    let answering = hosts.add("a", RECOVERING).await;
    let silent = hosts.add("b", OTHER).await;
    hosts.show("a", resting(1));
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
    let hosts = FakeHosts::new().await;
    let silent = hosts.add("b", OTHER).await;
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
async fn an_incomplete_pass_vouches_for_nothing_new() {
    let hosts = FakeHosts::new().await;
    let silent = hosts.add("b", OTHER).await;
    let unread = Arc::new(UnreadHosts::default());
    let mut reader = unread.reader();
    unread.read_while(true);
    // A pass that fails, here on a receipt it cannot read, proves no Host
    // unread.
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
    let hosts = FakeHosts::new().await;
    let silent = hosts.add("b", OTHER).await;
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
